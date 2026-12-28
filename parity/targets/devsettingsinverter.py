"""Golden cases of the inverter settings and their resolution.

The modules are ``devices/settings/invertersettings.py``, ``inverterresolution.py`` and
``invertermeasurement.py``.

``rust/crates/eos-devsettings`` declares ``InverterProfileAdjustment`` and
``InverterCommonSettings`` on ``eos-pydantic`` and ports the resolution functions and the
methods of the settings.

The inverter profiles come from stub stores (``devsettingscodec.StubProfileStore``) of real
``InverterProfile`` objects with real ``PrecomputedCurve`` curves. The store ``main`` holds
all profiles; ``broken-default`` and ``runtime-default`` replace the default profile
``generic-hybrid`` by an exception, for the fallback of
``resolve_operating_parameters_or_defaults``. The case ``stub_profiles`` records the stores
as data, so the Rust tests build the same stores.

The measurements come from a stub of ``get_measurement()``. Logged errors and warnings are
recorded with the result; debug messages are not.
"""

import asyncio
import contextlib
import dataclasses
import json
import math
from typing import Any, Iterator, Optional

from loguru import logger

from akkudoktoreos.core import coreabc
from akkudoktoreos.devices.profile.inverterprofile import InverterProfile
from akkudoktoreos.devices.profile.profilecurve import (
    CurveInterpolation,
    OutOfRangeBehavior,
    PrecomputedCurve,
)
from akkudoktoreos.devices.settings import inverterresolution as resolution
from akkudoktoreos.devices.settings.devicebasesettings import DevicesBaseSettings
from akkudoktoreos.devices.settings.inverterresolution import InverterOperatingPoint
from akkudoktoreos.devices.settings.invertersettings import (
    InverterCommonSettings,
    InverterProfileAdjustment,
)
from akkudoktoreos.utils.datetimeutil import to_duration
from parity import devsettingscodec as codec
from parity.case import Case
from parity.pydanticcodec import encode

REGISTRY = codec.Registry([InverterProfileAdjustment, InverterCommonSettings])
KINDS = ("python", "strict", "json", "json_strict")

# --------------------------------------------------------------------------------------
# Stub profiles
# --------------------------------------------------------------------------------------


def _curve(
    x: list[float], y: list[float], interpolation: str = "linear", oor: str = "clamp_to_nearest"
) -> dict[str, Any]:
    return {"x": x, "y": y, "interpolation": interpolation, "out_of_range": oor}


DC_TO_AC = _curve([0.05, 0.2, 0.5, 1.0], [0.9, 0.95, 0.965, 0.96])
AC_TO_DC = _curve([0.1, 0.5, 1.0], [0.93, 0.95, 0.94])


def _profile(model: str, **changes: Any) -> dict[str, Any]:
    profile: dict[str, Any] = {
        "inverter_model": model,
        "nominal_power_w": 10000.0,
        "max_ac_charge_power_w": None,
        "ac_charge_limits_total_charge": False,
        "dc_to_ac_efficiency": DC_TO_AC,
        "ac_to_dc_efficiency": AC_TO_DC,
        "power_derating": None,
        "standby_power_w": 0.0,
        "scale_efficiency_curves": False,
    }
    profile.update(changes)
    return profile


PROFILES: dict[str, Any] = {
    "generic-hybrid": _profile("Generic hybrid", nominal_power_w=None),
    "hybrid-10k": _profile(
        "Hybrid 10k",
        max_ac_charge_power_w=6000.0,
        ac_charge_limits_total_charge=True,
        power_derating=_curve([25.0, 45.0, 60.0, 70.0], [1.0, 0.9, 0.35, 0.0]),
    ),
    "hybrid-5k": _profile(
        "Hybrid 5k",
        nominal_power_w=5000.0,
        max_ac_charge_power_w=7000.0,
        power_derating=_curve([40.0, 70.0], [1.0, -0.5]),
    ),
    "cold": _profile(
        "Cold", nominal_power_w=3000.0, power_derating=_curve([-10.0, 0.0, 5.0], [0.0, 0.0, 1.0])
    ),
    "negative-zero": _profile(
        "Negative zero",
        nominal_power_w=3000.0,
        power_derating=_curve([-10.0, 0.0, 5.0], [-0.0, -0.0, 1.0]),
    ),
    "overheated": _profile(
        "Overheated", nominal_power_w=6000.0, power_derating=_curve([30.0, 40.0], [1.0, 0.0])
    ),
    "steps": _profile(
        "Steps",
        nominal_power_w=8000.0,
        dc_to_ac_efficiency=_curve([0.0, 0.3, 1.0], [0.8, 0.94, 0.97], "nearest"),
        ac_to_dc_efficiency=_curve([0.0, 0.5, 1.0], [0.9, 0.95, 0.96], "none"),
    ),
    "reject": _profile(
        "Reject",
        dc_to_ac_efficiency=_curve([0.1, 1.0], [0.95, 0.97], oor="reject"),
        power_derating=_curve([0.0, 50.0], [1.0, 0.5], oor="reject"),
    ),
    "zero-nominal": _profile("Zero nominal", nominal_power_w=0.0),
    "generic-total": _profile(
        "Generic total",
        nominal_power_w=None,
        max_ac_charge_power_w=2500.0,
        ac_charge_limits_total_charge=True,
    ),
    # Profiles that scale their curves to a single efficiency, with standby power; only the
    # calls over SCALED_NAMES use them.
    "scaled": _profile(
        "Scaled",
        standby_power_w=12.5,
        scale_efficiency_curves=True,
        max_ac_charge_power_w=6000.0,
        power_derating=_curve([45.0, 70.0], [1.0, 0.2]),
    ),
    "scaled-generic": _profile(
        "Scaled generic", nominal_power_w=None, standby_power_w=8.0, scale_efficiency_curves=True
    ),
    "scaled-zero": _profile("Scaled zero", nominal_power_w=0.0, scale_efficiency_curves=True),
    "standby": _profile("Standby", standby_power_w=25.0),
    "broken": ["ValueError", "Inverter profile 'broken' fails validation."],
    "unreadable": ["OSError", "Inverter profile 'unreadable' cannot be read."],
    "timeout": ["TimeoutError", "timeout"],
    "blocking": ["BlockingIOError", "[Errno 11] Resource temporarily unavailable"],
    "interrupted": ["InterruptedError", "[Errno 4] Interrupted system call"],
    "connection-reset": ["ConnectionResetError", "[Errno 104] Connection reset by peer"],
    "process-lookup": ["ProcessLookupError", "[Errno 3] No such process"],
    "unicode": ["UnicodeError", "inverter profile text is no UTF-8"],
    "runtime": ["RuntimeError", "The profile store failed."],
}
STORES: dict[str, dict[str, Any]] = {
    "main": PROFILES,
    "broken-default": {
        **PROFILES,
        "generic-hybrid": ["ValueError", "Inverter profile 'generic-hybrid' fails validation."],
    },
    "runtime-default": {
        **PROFILES,
        "generic-hybrid": ["RuntimeError", "The default profile store failed."],
    },
}
#: The stores of the case lookup_failure, left out of the cases over all stores: a derating
#: curve whose lookup raises a subclass of ValueError.
LOOKUP_FAILURE_STORES: dict[str, dict[str, Any]] = {
    "lookup-failure": {
        "decode-failure": _profile(
            "Decode failure",
            power_derating={
                **_curve([25.0, 45.0], [1.0, 0.9]),
                "raises": ["UnicodeError", "decode failure"],
            },
        ),
    },
}


class RaisingCurve:
    """A curve whose ``lookup`` raises ``[class, message]``; the rest is the precomputed curve."""

    def __init__(self, curve: PrecomputedCurve, raises: list[str]) -> None:
        """Keep the curve and the exception."""
        self.curve, self.raises = curve, raises

    def __getattr__(self, name: str) -> Any:
        """Read the precomputed curve."""
        return getattr(self.curve, name)

    def lookup(self, x: float) -> Optional[float]:
        """Raise the exception."""
        raise codec.exception(self.raises)


def _precomputed(spec: Optional[dict[str, Any]]) -> Optional[PrecomputedCurve]:
    if spec is None:
        return None
    curve = PrecomputedCurve.from_points(
        spec["x"],
        spec["y"],
        CurveInterpolation(spec["interpolation"]),
        OutOfRangeBehavior(spec["out_of_range"]),
    )
    if "raises" in spec:
        return RaisingCurve(curve, spec["raises"])  # type: ignore[return-value]
    return curve


def _inverter_profile(spec: dict[str, Any]) -> InverterProfile:
    dc_to_ac = _precomputed(spec["dc_to_ac_efficiency"])
    ac_to_dc = _precomputed(spec["ac_to_dc_efficiency"])
    if dc_to_ac is None or ac_to_dc is None:
        raise ValueError("A stub inverter profile needs both efficiency curves.")
    return InverterProfile(
        inverter_model=spec["inverter_model"],
        nominal_power_w=spec["nominal_power_w"],
        max_ac_charge_power_w=spec["max_ac_charge_power_w"],
        ac_charge_limits_total_charge=spec["ac_charge_limits_total_charge"],
        dc_to_ac_efficiency=dc_to_ac,
        ac_to_dc_efficiency=ac_to_dc,
        power_derating=_precomputed(spec["power_derating"]),
        standby_power_w=spec["standby_power_w"],
        scale_efficiency_curves=spec["scale_efficiency_curves"],
    )


def _compiled(profiles: dict[str, Any]) -> dict[str, Any]:
    return {
        name: codec.exception(spec) if isinstance(spec, list) else _inverter_profile(spec)
        for name, spec in profiles.items()
    }


COMPILED_STORES = {
    name: codec.StubProfileStore({"inverter": _compiled(profiles)})
    for name, profiles in {**STORES, **LOOKUP_FAILURE_STORES}.items()
}
STORE = COMPILED_STORES["main"]


def stub_profiles() -> dict[str, Any]:
    """Return the stub stores: per store and profile, the spec or ``[class, message]``.

    A copy without shared objects (the profiles share curve specs), so the case holds
    plain data.
    """
    copied: dict[str, Any] = json.loads(json.dumps({**STORES, **LOOKUP_FAILURE_STORES}))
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
    """Return a result as JSON data: dataclasses as dicts, tuples as lists."""
    if dataclasses.is_dataclass(value) and not isinstance(value, type):
        return {f.name: _plain(getattr(value, f.name)) for f in dataclasses.fields(value)}
    if isinstance(value, (list, tuple)):
        return [_plain(item) for item in value]
    return value


def _settings(document: dict[str, Any]) -> InverterCommonSettings:
    return InverterCommonSettings.model_validate(document)


def _point(spec: Optional[dict[str, Any]]) -> Optional[InverterOperatingPoint]:
    return None if spec is None else InverterOperatingPoint(**spec)


def _given_point(spec: dict[str, Any]) -> InverterOperatingPoint:
    return InverterOperatingPoint(**spec)


def _profile_of(name: str) -> Any:
    return STORE.get(type("Kind", (), {"profile_kind": "inverter"}), name)


# --------------------------------------------------------------------------------------
# Model cases
# --------------------------------------------------------------------------------------


def validate(model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model``, see ``devsettingscodec.validate``."""
    with codec.profile_store(STORE):
        return codec.validate(REGISTRY, model, data, kind)


# The registry of ``validate_as_base``, with the base class of the inverter settings.
BASE_REGISTRY = codec.Registry(
    [InverterProfileAdjustment, InverterCommonSettings, DevicesBaseSettings]
)


def validate_as_base(data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with ``DevicesBaseSettings``, the base class of the inverter settings."""
    with codec.profile_store(STORE):
        return codec.validate(BASE_REGISTRY, "DevicesBaseSettings", data, kind)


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
# Resolution functions (inverterresolution)
# --------------------------------------------------------------------------------------


def curve_over_max_power(curve: dict[str, Any], scale: float) -> Any:
    """``_curve_over_max_power`` of a stub curve."""
    return _plain(resolution._curve_over_max_power(_precomputed(curve), scale))  # type: ignore[arg-type]


def resolve_nominal_power_w(document: dict[str, Any], profile: str) -> float:
    """``resolve_nominal_power_w`` of the settings and a stub profile."""
    return resolution.resolve_nominal_power_w(_settings(document), _profile_of(profile))


def resolve_inverter_parameters(
    document: dict[str, Any], profile: str, point: dict[str, Any], allow_zero_power: bool
) -> Any:
    """``resolve_inverter_parameters`` of the settings, a stub profile and a point."""
    return _plain(
        resolution.resolve_inverter_parameters(
            _settings(document), _profile_of(profile), _given_point(point), allow_zero_power
        )
    )


def resolve_inverter_parameters_without_profile(
    document: dict[str, Any], point: dict[str, Any]
) -> Any:
    """``resolve_inverter_parameters_without_profile`` of the settings at a point."""
    return _plain(
        resolution.resolve_inverter_parameters_without_profile(
            _settings(document), _given_point(point)
        )
    )


def check_inverter_adjustment(document: dict[str, Any], nominal_power_w: float) -> list[str]:
    """``check_inverter_adjustment`` with parameters of the given nominal power."""
    parameters = resolution.InverterOperatingParameters(
        temperature_degC=45.0,
        nominal_power_w=nominal_power_w,
        power_fraction=1.0,
        max_power_w=nominal_power_w,
        max_ac_charge_power_w=nominal_power_w,
        ac_charge_limits_total_charge=False,
        dc_to_ac_efficiency_curve=((0.0, 1.0), (1.0, 1.0)),
        ac_to_dc_efficiency_curve=((0.0, 1.0), (1.0, 1.0)),
        dc_to_ac_efficiency=1.0,
        ac_to_dc_efficiency=1.0,
    )
    return resolution.check_inverter_adjustment(_settings(document), parameters)


# --------------------------------------------------------------------------------------
# Methods of InverterCommonSettings
# --------------------------------------------------------------------------------------


def _method(document: dict[str, Any], call: Any, store: str = "main") -> dict[str, Any]:
    """Run ``call(settings)`` with a stub store; the result and the logged messages."""
    with codec.profile_store(COMPILED_STORES[store]), _logs() as logs:
        result = _plain(call(_settings(document)))
    return {"result": result, "logs": logs}


def load_inverter_profile(document: dict[str, Any]) -> dict[str, Any]:
    """``InverterCommonSettings._load_inverter_profile``: the model name of the profile."""
    return _method(document, lambda settings: settings._load_inverter_profile().inverter_model)


def resolve_operating_parameters(
    document: dict[str, Any], point: Optional[dict[str, Any]]
) -> dict[str, Any]:
    """``InverterCommonSettings.resolve_operating_parameters``."""
    return _method(document, lambda settings: settings.resolve_operating_parameters(_point(point)))


def resolve_operating_parameters_or_defaults(
    document: dict[str, Any], point: Optional[dict[str, Any]], report: bool, store: str
) -> dict[str, Any]:
    """``InverterCommonSettings.resolve_operating_parameters_or_defaults`` with a store."""
    return _method(
        document,
        lambda settings: settings.resolve_operating_parameters_or_defaults(_point(point), report),
        store,
    )


def check_profile(document: dict[str, Any]) -> dict[str, Any]:
    """``InverterCommonSettings.check_profile``."""
    return _method(document, lambda settings: settings.check_profile())


#: The calls of the case lookup_failure: a lookup of the derating curve raises.
LOOKUP_FAILURE_CALLS: dict[str, Any] = {
    "resolve_operating_parameters": lambda settings: settings.resolve_operating_parameters(),
    "check_profile": lambda settings: settings.check_profile(),
    "effective_parameters": lambda settings: settings._effective_parameters(),
    "dump": lambda settings: settings.model_dump(
        mode="json",
        include={
            "effective_nominal_power_w": True,
            "effective_max_power_w": True,
            "effective_dc_to_ac_efficiency": True,
        },
    ),
}


def lookup_failure(document: dict[str, Any], store: str, call: str) -> dict[str, Any]:
    """A call of ``LOOKUP_FAILURE_CALLS`` with a store of ``LOOKUP_FAILURE_STORES``."""
    return _method(document, LOOKUP_FAILURE_CALLS[call], store)


def uses_profile(document: dict[str, Any], kind: str, name: str) -> bool:
    """``InverterCommonSettings.uses_profile``."""
    return _settings(document).uses_profile(kind, name)


def to_inverter_params(
    document: dict[str, Any], snapshot: Optional[dict[str, Any]], battery_index: Optional[int]
) -> dict[str, Any]:
    """``to_inverter_params`` of no snapshot or one resolved strictly at ``snapshot``."""

    def call(settings: InverterCommonSettings) -> Any:
        parameters = None
        if snapshot is not None:
            parameters = settings.resolve_operating_parameters(_point(snapshot))
        return settings.to_inverter_params(parameters, battery_index)

    return _method(document, call)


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
    """``InverterCommonSettings.measure_operating_point`` of stub measurements."""
    with _measurement(values):
        return _method(document, lambda settings: asyncio.run(settings.measure_operating_point()))


def resolve_current_operating_parameters(
    document: dict[str, Any], values: dict[str, Any]
) -> dict[str, Any]:
    """``resolve_current_operating_parameters`` of stub measurements."""
    with _measurement(values):
        return _method(
            document,
            lambda settings: asyncio.run(settings.resolve_current_operating_parameters()),
        )


def resolve_current_operating_parameters_or_defaults(
    document: dict[str, Any], values: dict[str, Any], report: bool
) -> dict[str, Any]:
    """``resolve_current_operating_parameters_or_defaults`` of stub measurements."""
    with _measurement(values):
        return _method(
            document,
            lambda settings: asyncio.run(
                settings.resolve_current_operating_parameters_or_defaults(report=report)
            ),
        )


# --------------------------------------------------------------------------------------
# Inputs
# --------------------------------------------------------------------------------------

INVERTER: dict[str, Any] = {"device_id": "inverter1"}
ADJUSTED: dict[str, Any] = {
    "device_id": "inverter1",
    "profile_adjustment": {
        "nominal_power_w": 8000,
        "max_power_w": 7000.0,
        "max_ac_charge_power_w": 4000.0,
        "ac_to_dc_efficiency": 0.92,
        "dc_to_ac_efficiency": 0.95,
        "ac_charge_limits_total_charge": False,
    },
    "dc_to_ac_efficiency_reference_load_fraction": 0.1,
    "battery_id": "battery1",
}
CURVED: dict[str, Any] = {
    "device_id": "inverter1",
    "profile_adjustment": {
        "max_power_w": 6000.0,
        "dc_to_ac_efficiency_curve": [[0.05, 0.9], [0.4, 0.96], [1.0, 0.95]],
    },
}
NO_AC: dict[str, Any] = {
    "device_id": "inverter1",
    "profile_adjustment": {"ac_to_dc_efficiency": 0, "dc_to_ac_efficiency": 0.97},
}
ABOVE: dict[str, Any] = {
    "device_id": "inverter1",
    "profile_adjustment": {"max_power_w": 20000.0, "max_ac_charge_power_w": 12000.5},
}
NOMINAL: dict[str, Any] = {
    "device_id": "inverter1",
    "profile_adjustment": {"nominal_power_w": 4600.0, "max_ac_charge_power_w": 0},
}
DOCUMENTS = [INVERTER, ADJUSTED, CURVED, NO_AC, ABOVE, NOMINAL]
POINTS: list[dict[str, Any]] = [
    {},
    {"temperature_degC": 25.0},
    {"temperature_degC": 55.5},
    {"temperature_degC": 70.0},
    {"temperature_degC": 80.0},
    {"temperature_degC": -20.0},
    {"temperature_degC": 2.5},
    {"temperature_degC": 60.0},
]
#: Temperatures the derating curves cannot all look up: a linear curve reads past its segments
#: at NaN (``IndexError``).
LOOKUP_POINTS: list[dict[str, Any]] = [
    {"temperature_degC": math.nan},
    {"temperature_degC": math.inf},
    {"temperature_degC": -math.inf},
]
#: The profiles left out of the calls over all profiles.
SCALED_NAMES = ("scaled", "scaled-generic", "scaled-zero", "standby")
PROFILE_NAMES = [
    name
    for name, spec in PROFILES.items()
    if not isinstance(spec, list) and name not in SCALED_NAMES
]
ALL_NAMES = [*(name for name in PROFILES if name not in SCALED_NAMES), "missing"]
#: Single efficiencies a scaling profile fits its curves to, at each installed limit.
SCALING: list[tuple[str, dict[str, Any]]] = [
    ("none", {}),
    (
        "output limit alone",
        {
            "nominal_power_w": 10000.0,
            "max_power_w": 3000.0,
            "dc_to_ac_efficiency": 0.93,
            "ac_to_dc_efficiency": 0.92,
        },
    ),
    ("both", {"dc_to_ac_efficiency": 0.94, "ac_to_dc_efficiency": 0.9}),
    (
        "limited",
        {
            "nominal_power_w": 8000.0,
            "max_power_w": 5000.0,
            "max_ac_charge_power_w": 2000.0,
            "dc_to_ac_efficiency": 0.93,
            "ac_to_dc_efficiency": 0.91,
        },
    ),
    ("limit above", {"max_power_w": 12000.0, "dc_to_ac_efficiency": 0.97}),
    ("no ac charging", {"dc_to_ac_efficiency": 0.95, "ac_to_dc_efficiency": 0}),
    ("zero ac power", {"max_ac_charge_power_w": 0, "ac_to_dc_efficiency": 0.92}),
    (
        "curve",
        {
            "dc_to_ac_efficiency": 0.95,
            "dc_to_ac_efficiency_curve": [[0.0, 0.8], [1.0, 0.99]],
            "ac_to_dc_efficiency": 1,
        },
    ),
]


def _scaling_calls() -> Iterator[tuple[str, dict[str, Any], str]]:
    """Label, document and profile of each adjustment with each profile of SCALED_NAMES."""
    for name in SCALED_NAMES:
        for label, adjustment in SCALING:
            document = {"device_id": "inverter1", "profile_adjustment": adjustment}
            yield f"{name} {label}", _with_profile(document, name), name


def _with_profile(document: dict[str, Any], name: str) -> dict[str, Any]:
    return {**document, "inverter_profile": name}


def _calls(
    case: Case, model: str, inputs: list[tuple[str, Any]], kinds: tuple[str, ...] = KINDS
) -> None:
    for label, value in inputs:
        if model == "InverterCommonSettings" and isinstance(value, dict):
            # The default factory of device_id draws a random id.
            value = {"device_id": "inverter1", **value}
        for kind in kinds:
            data = json.dumps(value) if kind.startswith("json") else encode(value)
            case.call(f"{model} {kind} {label}", model, data, kind)


# --------------------------------------------------------------------------------------
# Cases
# --------------------------------------------------------------------------------------


def _validate_case() -> Case:
    case = Case(
        "devsettings/inverter/validate",
        validate,
        "model_validate and model_validate_json of the inverter settings: defaults, full "
        "documents, each constraint broken once and every rule of the efficiency curve.",
    )
    _calls(
        case,
        "InverterProfileAdjustment",
        [
            ("defaults", {}),
            ("full", ADJUSTED["profile_adjustment"]),
            ("curve", CURVED["profile_adjustment"]),
            ("nominal zero", {"nominal_power_w": 0}),
            ("nominal int", {"nominal_power_w": 5000}),
            ("nominal string", {"nominal_power_w": "5000"}),
            ("max power negative", {"max_power_w": -1.0}),
            ("ac charge zero", {"max_ac_charge_power_w": 0}),
            ("ac charge negative", {"max_ac_charge_power_w": -0.5}),
            ("ac to dc zero", {"ac_to_dc_efficiency": 0}),
            ("ac to dc above one", {"ac_to_dc_efficiency": 1.01}),
            ("dc to ac zero", {"dc_to_ac_efficiency": 0.0}),
            ("dc to ac one", {"dc_to_ac_efficiency": 1}),
            ("total charge string", {"ac_charge_limits_total_charge": "yes"}),
            ("total charge int", {"ac_charge_limits_total_charge": 1}),
            ("curve one point", {"dc_to_ac_efficiency_curve": [[0.5, 0.9]]}),
            ("curve empty", {"dc_to_ac_efficiency_curve": []}),
            ("curve fraction above", {"dc_to_ac_efficiency_curve": [[0.0, 0.9], [1.5, 0.9]]}),
            ("curve fraction below", {"dc_to_ac_efficiency_curve": [[-0.1, 0.9], [1.0, 0.9]]}),
            ("curve efficiency zero", {"dc_to_ac_efficiency_curve": [[0.0, 0.0], [1.0, 0.9]]}),
            ("curve efficiency above", {"dc_to_ac_efficiency_curve": [[0.0, 0.9], [1.0, 1.2]]}),
            ("curve duplicate", {"dc_to_ac_efficiency_curve": [[0.5, 0.9], [0.5, 0.95]]}),
            ("curve unsorted", {"dc_to_ac_efficiency_curve": [[0.8, 0.9], [0.2, 0.95]]}),
            ("curve ints", {"dc_to_ac_efficiency_curve": [[0, 1], [1, 1]]}),
            ("curve triple", {"dc_to_ac_efficiency_curve": [[0.0, 0.9, 1.0], [1.0, 0.9]]}),
            ("curve strings", {"dc_to_ac_efficiency_curve": [["0.1", "0.9"], ["1", "0.95"]]}),
            ("curve not a list", {"dc_to_ac_efficiency_curve": 0.9}),
            ("extra", {"unknown": 1}),
        ],
    )
    _calls(
        case,
        "InverterProfileAdjustment",
        [
            ("nominal inf", {"nominal_power_w": math.inf}),
            ("ac to dc nan", {"ac_to_dc_efficiency": math.nan}),
            ("curve nan", {"dc_to_ac_efficiency_curve": [[0.0, math.nan], [1.0, 0.9]]}),
            ("curve inf", {"dc_to_ac_efficiency_curve": [[0.0, 0.9], [math.inf, 0.9]]}),
            ("curve tuples", {"dc_to_ac_efficiency_curve": [(0.0, 0.9), (1.0, 0.95)]}),
        ],
        ("python", "strict"),
    )
    _calls(
        case,
        "InverterCommonSettings",
        [
            ("defaults", {}),
            ("adjusted", ADJUSTED),
            ("curved", CURVED),
            ("profile", {"inverter_profile": "hybrid-10k"}),
            ("profile empty", {"inverter_profile": ""}),
            ("profile int", {"inverter_profile": 5}),
            ("reference zero", {"dc_to_ac_efficiency_reference_load_fraction": 0}),
            ("reference one", {"dc_to_ac_efficiency_reference_load_fraction": 1.0}),
            ("reference above", {"dc_to_ac_efficiency_reference_load_fraction": 1.5}),
            ("reference negative", {"dc_to_ac_efficiency_reference_load_fraction": -0.01}),
            ("battery id none", {"battery_id": None}),
            ("battery id int", {"battery_id": 3}),
            ("adjustment none", {"profile_adjustment": None}),
            ("adjustment broken", {"profile_adjustment": {"nominal_power_w": -5}}),
            ("adjustment curve broken", {"profile_adjustment": {"dc_to_ac_efficiency_curve": []}}),
            ("device id empty", {"device_id": ""}),
            ("extra", {"ports": []}),
        ],
    )
    _calls(
        case,
        "InverterCommonSettings",
        [("reference nan", {"dc_to_ac_efficiency_reference_load_fraction": math.nan})],
        ("python",),
    )
    # An instance of the nested model, as an in-process caller builds it.
    _calls(
        case,
        "InverterCommonSettings",
        [("instance", {"profile_adjustment": InverterProfileAdjustment(max_power_w=4000.0)})],
        ("python", "strict"),
    )
    return case


def _assign_case() -> Case:
    case = Case(
        "devsettings/inverter/assign",
        assign,
        "Assignment to the inverter settings (validate_assignment): the field validators run "
        "again.",
    )
    for model, data, field, value in (
        ("InverterProfileAdjustment", {}, "nominal_power_w", 9000),
        ("InverterProfileAdjustment", {}, "nominal_power_w", 0),
        ("InverterProfileAdjustment", {}, "dc_to_ac_efficiency_curve", [[0.0, 0.9], [1.0, 0.97]]),
        ("InverterProfileAdjustment", {}, "dc_to_ac_efficiency_curve", [[0.0, 0.9]]),
        ("InverterCommonSettings", INVERTER, "inverter_profile", "hybrid-5k"),
        ("InverterCommonSettings", INVERTER, "inverter_profile", ""),
        ("InverterCommonSettings", INVERTER, "dc_to_ac_efficiency_reference_load_fraction", 2),
        ("InverterCommonSettings", INVERTER, "profile_adjustment", {"max_power_w": 10.0}),
        ("InverterCommonSettings", INVERTER, "profile_adjustment", {"max_power_w": 0}),
        ("InverterCommonSettings", INVERTER, "battery_id", "battery2"),
    ):
        case.call(f"{model} {field}={value!r}", model, encode(data), field, encode(value))
    return case


def _dump_case() -> Case:
    case = Case(
        "devsettings/inverter/dump",
        dump,
        "model_dump and model_dump_json of the inverter settings with the computed fields of "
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
        for label, document in (("full", ADJUSTED), ("curve", CURVED)):
            case.call(
                f"InverterProfileAdjustment {label} {option!r}",
                "InverterProfileAdjustment",
                encode(document["profile_adjustment"]),
                option,
            )
        case.call(
            f"InverterCommonSettings adjusted {option!r}",
            "InverterCommonSettings",
            encode(_with_profile(ADJUSTED, "hybrid-10k")),
            option,
        )
        case.call(
            f"InverterCommonSettings defaults {option!r}",
            "InverterCommonSettings",
            encode(INVERTER),
            option,
        )
    for name in ALL_NAMES:
        for index, document in enumerate(DOCUMENTS):
            case.call(
                f"InverterCommonSettings {name} doc #{index}",
                "InverterCommonSettings",
                encode(_with_profile(document, name)),
                {"mode": "json"},
            )
    # The store error that no ``except`` of the reference resolution catches fails the dump
    # where an effective field is dumped, and only there (``include`` as a dict: the codec
    # writes no sets).
    for label, option in (
        (
            "include",
            {"include": {"device_id": True, "inverter_profile": True, "measurement_keys": True}},
        ),
        ("include effective", {"include": {"device_id": True, "effective_max_power_w": True}}),
        (
            "include json",
            {
                "mode": "json",
                "include": {"device_id": True, "inverter_profile": True, "measurement_keys": True},
            },
        ),
    ):
        case.call(
            f"InverterCommonSettings runtime {label}",
            "InverterCommonSettings",
            encode(_with_profile(INVERTER, "runtime")),
            option,
        )
    return case


def _validate_as_base_case() -> Case:
    case = Case(
        "devsettings/inverter/validate_as_base",
        validate_as_base,
        "DevicesBaseSettings.model_validate of an InverterCommonSettings instance, which "
        "pydantic keeps as it is (a subclass), and of a dict, which gives the base class.",
    )
    with codec.profile_store(STORE):
        instance = InverterCommonSettings.model_validate(ADJUSTED)
    for kind in ("python", "strict"):
        case.call(f"inverter instance {kind}", encode(instance), kind)
        case.call(f"dict {kind}", encode(INVERTER), kind)
    return case


def _describe_case() -> Case:
    case = Case(
        "devsettings/inverter/describe",
        describe,
        "model_fields and model_computed_fields of the inverter settings.",
    )
    for model in REGISTRY.models:
        case.call(model, model)
    return case


def _stub_profiles_case() -> Case:
    case = Case(
        "devsettings/inverter/stub_profiles",
        stub_profiles,
        "The stub inverter profile stores the other inverter cases resolve with, as data.",
    )
    case.call("stores")
    return case


def _resolution_cases() -> list[Case]:
    curve = Case(
        "devsettings/inverter/curve_over_max_power",
        curve_over_max_power,
        "_curve_over_max_power: curves cut at the maximum power, the end value, a curve "
        "left with one point, REJECT and NONE curves without an end value.",
    )
    for spec in (
        DC_TO_AC,
        AC_TO_DC,
        _curve([0.0, 1.0], [0.97, 0.97]),
        _curve([0.6, 0.9], [0.9, 0.95]),
        _curve([0.1, 0.4], [0.9, 0.95], oor="reject"),
        _curve([0.0, 0.3, 0.7], [0.9, 0.95, 0.96], "none"),
        _curve([0.0, 0.3, 0.7], [0.9, 0.95, 0.96], "nearest"),
    ):
        for scale in (1.0, 1.25, 2.0, 3.0, 10.0 / 7.0, 20.0, 0.5, math.nan):
            curve.call(f"{spec['x']} {spec['interpolation']} x{scale!r}", spec, scale)
    nominal = Case(
        "devsettings/inverter/resolve_nominal_power_w",
        resolve_nominal_power_w,
        "resolve_nominal_power_w: the adjustment, the profile, the generic profile's error.",
    )
    for name in PROFILE_NAMES:
        for index, document in enumerate((INVERTER, NOMINAL)):
            nominal.call(f"{name} doc #{index}", _with_profile(document, name), name)
    parameters = Case(
        "devsettings/inverter/resolve_inverter_parameters",
        resolve_inverter_parameters,
        "resolve_inverter_parameters of each document and stub profile at temperatures "
        "across the derating curves, with and without allow_zero_power.",
    )
    for name in PROFILE_NAMES:
        for index, document in enumerate(DOCUMENTS):
            for point in POINTS[1:]:
                for allow in (False, True):
                    parameters.call(
                        f"{name} doc #{index} {point} allow={allow}",
                        _with_profile(document, name),
                        name,
                        point,
                        allow,
                    )
    for name in PROFILE_NAMES:
        for point in LOOKUP_POINTS:
            for allow in (False, True):
                parameters.call(
                    f"{name} {point} allow={allow}",
                    _with_profile(INVERTER, name),
                    name,
                    point,
                    allow,
                )
    for label, document, name in _scaling_calls():
        for point in (POINTS[1], POINTS[2]):
            parameters.call(f"{label} {point}", document, name, point, False)
    without = Case(
        "devsettings/inverter/resolve_inverter_parameters_without_profile",
        resolve_inverter_parameters_without_profile,
        "resolve_inverter_parameters_without_profile: the fallback values and their "
        "descriptions for each document.",
    )
    for index, document in enumerate(
        [
            *DOCUMENTS,
            {
                "device_id": "inverter1",
                "profile_adjustment": {"ac_to_dc_efficiency": 0.9, "dc_to_ac_efficiency": 0.9},
            },
            {
                "device_id": "inverter1",
                "profile_adjustment": {"nominal_power_w": 3000, "max_power_w": 5000},
            },
        ]
    ):
        for point in POINTS[:3]:
            without.call(f"doc #{index} {point}", document, point)
    check = Case(
        "devsettings/inverter/check_inverter_adjustment",
        check_inverter_adjustment,
        "check_inverter_adjustment: limits above, at and below the nominal power.",
    )
    for index, document in enumerate(DOCUMENTS):
        for nominal_power_w in (4000.0, 7000.0, 12000.5, 25000.0):
            check.call(f"doc #{index} nominal {nominal_power_w}", document, nominal_power_w)
    return [curve, nominal, parameters, without, check]


def _lookup_failure_case() -> Case:
    case = Case(
        "devsettings/inverter/lookup_failure",
        lookup_failure,
        "A derating curve whose lookup raises UnicodeError, a subclass of ValueError: the "
        "resolution and check_profile raise it, the effective parameters and the computed "
        "fields take it for an unresolvable inverter.",
    )
    for store, profiles in LOOKUP_FAILURE_STORES.items():
        for name in profiles:
            for call in LOOKUP_FAILURE_CALLS:
                case.call(f"{store} {name} {call}", _with_profile(INVERTER, name), store, call)
    return case


def _method_cases() -> list[Case]:
    load = Case(
        "devsettings/inverter/load_inverter_profile",
        load_inverter_profile,
        "_load_inverter_profile: the profile, or the error naming the inverter; other "
        "exceptions of the store go through.",
    )
    for name in ALL_NAMES:
        load.call(name, _with_profile(INVERTER, name))
    strict = Case(
        "devsettings/inverter/resolve_operating_parameters",
        resolve_operating_parameters,
        "resolve_operating_parameters at the reference point and given points.",
    )
    for name in ALL_NAMES:
        for index, document in enumerate(DOCUMENTS[:3]):
            for point in (None, POINTS[3], POINTS[4]):
                strict.call(f"{name} doc #{index} {point}", _with_profile(document, name), point)
    for name in PROFILE_NAMES:
        for point in LOOKUP_POINTS:
            strict.call(f"{name} {point}", _with_profile(INVERTER, name), point)
    defaults = Case(
        "devsettings/inverter/resolve_operating_parameters_or_defaults",
        resolve_operating_parameters_or_defaults,
        "resolve_operating_parameters_or_defaults: the default profile, the fallback nominal "
        "power, no usable profile, zero power, and their logs.",
    )
    for store in STORES:
        for name in ALL_NAMES:
            for index, document in enumerate(DOCUMENTS):
                for point in (None, POINTS[4]):
                    for report in (True, False):
                        if store != "main" and (index > 1 or report is False):
                            continue
                        defaults.call(
                            f"{store} {name} doc #{index} {point} report={report}",
                            _with_profile(document, name),
                            point,
                            report,
                            store,
                        )
    for name in PROFILE_NAMES:
        for point in LOOKUP_POINTS:
            defaults.call(
                f"main {name} {point} report=True",
                _with_profile(INVERTER, name),
                point,
                True,
                "main",
            )
    check = Case(
        "devsettings/inverter/check_profile",
        check_profile,
        "check_profile: errors of the resolution, warnings for limits without effect.",
    )
    for name in ALL_NAMES:
        for index, document in enumerate(DOCUMENTS):
            check.call(f"{name} doc #{index}", _with_profile(document, name))
    uses = Case(
        "devsettings/inverter/uses_profile",
        uses_profile,
        "uses_profile of the kind and name.",
    )
    for kind, name in (
        ("inverter", "generic-hybrid"),
        ("inverter", "hybrid-10k"),
        ("battery", "generic-hybrid"),
        ("Inverter", "generic-hybrid"),
    ):
        uses.call(f"{kind} {name}", INVERTER, kind, name)
    params = Case(
        "devsettings/inverter/to_inverter_params",
        to_inverter_params,
        "to_inverter_params of no snapshot and of resolved snapshots, with battery indexes.",
    )
    for name in ALL_NAMES:
        for index, document in enumerate(DOCUMENTS):
            for snapshot, battery_index in ((None, None), (POINTS[2], 0), (POINTS[3], 2)):
                params.call(
                    f"{name} doc #{index} {snapshot} battery={battery_index}",
                    _with_profile(document, name),
                    snapshot,
                    battery_index,
                )
    for label, document, _ in _scaling_calls():
        params.call(label, document, POINTS[2], 0)
    params.call(
        "negative battery index",
        _with_profile(DOCUMENTS[0], "hybrid-10k"),
        POINTS[2],
        -1,
    )
    return [load, strict, defaults, check, uses, params]


def _measurement_cases() -> list[Case]:
    point = Case(
        "devsettings/inverter/measure_operating_point",
        measure_operating_point,
        "measure_operating_point of stub measurements: values, the default for missing and "
        "non-finite values, failed queries and their warnings.",
    )
    for label, values in (
        ("none", {}),
        ("value", {"inverter1-temperature-degc": 31.5}),
        ("negative", {"inverter1-temperature-degc": -4.0}),
        ("nan", {"inverter1-temperature-degc": math.nan}),
        ("inf", {"inverter1-temperature-degc": -math.inf}),
        ("null", {"inverter1-temperature-degc": None}),
        ("other key", {"inverter2-temperature-degc": 10.0}),
        ("raises", {"inverter1-temperature-degc": ["raise", "ValueError", "no data"]}),
        ("raises os", {"inverter1-temperature-degc": ["raise", "OSError", "disk"]}),
    ):
        point.call(label, INVERTER, values)
    current = Case(
        "devsettings/inverter/resolve_current_operating_parameters",
        resolve_current_operating_parameters,
        "resolve_current_operating_parameters at measured temperatures.",
    )
    current_defaults = Case(
        "devsettings/inverter/resolve_current_operating_parameters_or_defaults",
        resolve_current_operating_parameters_or_defaults,
        "resolve_current_operating_parameters_or_defaults at measured temperatures, with the "
        "logs of the measurement and the defaults.",
    )
    for name in ALL_NAMES:
        for label, values in (
            ("hot", {"inverter1-temperature-degc": 75.0}),
            ("missing", {}),
            ("raises", {"inverter1-temperature-degc": ["raise", "ValueError", "no data"]}),
        ):
            document = _with_profile(INVERTER, name)
            current.call(f"{name} {label}", document, values)
            for report in (True, False):
                current_defaults.call(f"{name} {label} report={report}", document, values, report)
    return [point, current, current_defaults]


def record() -> list[Case]:
    """Return the golden cases of the inverter settings."""
    return [
        _validate_case(),
        _assign_case(),
        _dump_case(),
        _describe_case(),
        _validate_as_base_case(),
        _stub_profiles_case(),
        *_resolution_cases(),
        *_method_cases(),
        _lookup_failure_case(),
        *_measurement_cases(),
    ]
