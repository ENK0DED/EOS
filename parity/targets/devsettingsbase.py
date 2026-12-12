"""Golden cases of ``devices/settings/devicebasesettings.py`` and ``gridsettings.py``.

``rust/crates/eos-devsettings`` declares ``DevicesBaseSettings`` and
``GridConnectionSettings`` on ``eos-pydantic`` and replays what pydantic does with them: the
defaults, a full document, each constraint broken once, assignment, the dumps and the field
descriptions. The random device id of ``device_default_id`` is recorded by its shape.
"""

import json
import math
import random
import string
from typing import Any

import numpy as np

from akkudoktoreos.devices.settings.devicebasesettings import (
    DevicesBaseSettings,
    device_default_id,
)
from akkudoktoreos.devices.settings.gridsettings import GridConnectionSettings
from parity import devsettingscodec as codec
from parity.case import Case
from parity.pydanticcodec import encode

REGISTRY = codec.Registry([DevicesBaseSettings, GridConnectionSettings])

KINDS = ("python", "strict", "json", "json_strict")


def validate(model: str, data: Any, kind: str) -> dict[str, Any]:
    """Validate ``data`` with the model named ``model``, see ``devsettingscodec.validate``."""
    return codec.validate(REGISTRY, model, data, kind)


def assign(model: str, data: Any, field: str, value: Any) -> dict[str, Any]:
    """Validate ``data`` and assign ``value`` to ``field``, see ``devsettingscodec.assign``."""
    return codec.assign(REGISTRY, model, data, field, value)


def dump(model: str, data: Any, options: dict[str, Any]) -> dict[str, Any]:
    """Return the dumps of a validated model, see ``devsettingscodec.dump``."""
    return codec.dump(REGISTRY, model, data, options)


def describe(model: str) -> dict[str, Any]:
    """Return the field descriptions of a model, see ``devsettingscodec.describe``."""
    return codec.describe(REGISTRY, model)


def device_default_id_shape(count: int) -> dict[str, Any]:
    """Draw ``count`` ids and return what every id shares: length, alphabet, all distinct."""
    alphabet = string.ascii_letters + string.digits
    ids = [device_default_id() for _ in range(count)]
    return {
        "lengths": sorted({len(text) for text in ids}),
        "in_alphabet": all(all(char in alphabet for char in text) for text in ids),
        "distinct": len(set(ids)) == len(ids),
        "alphabet": alphabet,
    }


def device_default_id_bytes(data: list[int]) -> str:
    """``device_default_id`` with ``os.urandom`` replaced by the bytes ``data``.

    ``secrets.choice`` draws through ``SystemRandom.getrandbits``, which reads
    ``random._urandom`` (``os.urandom``) one byte per draw. Once the bytes run out, the stub
    raises ``OSError(5, "Input/output error")``, as a failing random source does.
    """
    source = iter(data)

    def urandom(size: int) -> bytes:
        if size != 1:
            raise AssertionError(f"expected one byte, got a request of {size}")
        try:
            return bytes([next(source)])
        except StopIteration:
            raise OSError(5, "Input/output error") from None

    original = random._urandom  # type: ignore[attr-defined]
    setattr(random, "_urandom", urandom)
    try:
        return device_default_id()
    finally:
        setattr(random, "_urandom", original)


def _random_floats(seed: int, count: int, low: float, high: float) -> list[float]:
    """Return ``count`` floats with full mantissas in ``[low, high)``, from a pinned seed."""
    rng = np.random.default_rng(seed)
    return [float(value) for value in rng.uniform(low, high, count)]


def _calls(
    case: Case, model: str, inputs: list[tuple[str, Any]], kinds: tuple[str, ...] = KINDS
) -> None:
    """Record ``validate`` of ``model`` for each labelled input."""
    for label, value in inputs:
        for kind in kinds:
            data = json.dumps(value) if kind.startswith("json") else encode(value)
            case.call(f"{model} {kind} {label}", model, data, kind)


BASE = {"device_id": "battery1"}
GRID = {
    "import_limit_w": 11000,
    "export_limit_w": 7000.5,
    "import_limit_penalty_eur_per_kwh": 12.25,
}


def _validate_case() -> Case:
    case = Case(
        "devsettings/base/validate",
        validate,
        "model_validate and model_validate_json of DevicesBaseSettings and "
        "GridConnectionSettings: defaults, a full document, each constraint broken once, "
        "lax and strict input, random full-mantissa limits.",
    )
    _calls(
        case,
        "DevicesBaseSettings",
        [
            ("id", BASE),
            ("empty id", {"device_id": ""}),
            ("int id", {"device_id": 5}),
            ("none id", {"device_id": None}),
            ("extra ignored", {**BASE, "capacity_wh": 8000}),
        ],
    )
    _calls(
        case,
        "DevicesBaseSettings",
        [("bytes id", {"device_id": b"ev1"}), ("not a dict", ["device_id", "x"])],
        ("python", "strict"),
    )
    grid_inputs: list[tuple[str, Any]] = [
        ("defaults", {}),
        ("full", GRID),
        ("import zero", {"import_limit_w": 0}),
        ("import negative", {"import_limit_w": -1.5}),
        ("import none", {"import_limit_w": None}),
        ("import string", {"import_limit_w": "11000.5"}),
        ("import bool", {"import_limit_w": True}),
        ("export zero", {"export_limit_w": 0.0}),
        ("export list", {"export_limit_w": [1.0]}),
        ("penalty zero", {"import_limit_penalty_eur_per_kwh": 0}),
        ("penalty negative", {"import_limit_penalty_eur_per_kwh": -0.01}),
        ("penalty none", {"import_limit_penalty_eur_per_kwh": None}),
        ("penalty int", {"import_limit_penalty_eur_per_kwh": 3}),
        ("extra ignored", {**GRID, "max_grid_import_power_w": 5}),
    ]
    _calls(case, "GridConnectionSettings", grid_inputs)
    _calls(
        case,
        "GridConnectionSettings",
        [
            ("import nan", {"import_limit_w": math.nan}),
            ("import inf", {"import_limit_w": math.inf}),
            ("export -inf", {"export_limit_w": -math.inf}),
            ("penalty nan", {"import_limit_penalty_eur_per_kwh": math.nan}),
            ("import string inf", {"import_limit_w": "inf"}),
            ("import huge int", {"import_limit_w": 10**400}),
        ],
        ("python", "strict"),
    )
    for text in (
        '{"import_limit_w": NaN}',
        '{"export_limit_w": Infinity}',
        '{"import_limit_w": 1e400}',
        '{"import_limit_w": "nan"}',
        '{"import_limit_penalty_eur_per_kwh": 1e-320}',
    ):
        for kind in ("json", "json_strict"):
            case.call(f"GridConnectionSettings {kind} {text}", "GridConnectionSettings", text, kind)
    limits = _random_floats(11, 8, -2000.0, 20000.0)
    penalties = _random_floats(12, 8, -1.0, 20.0)
    _calls(
        case,
        "GridConnectionSettings",
        [
            (
                f"random #{index}",
                {
                    "import_limit_w": limit,
                    "export_limit_w": abs(limit) + 0.5,
                    "import_limit_penalty_eur_per_kwh": penalty,
                },
            )
            for index, (limit, penalty) in enumerate(zip(limits, penalties))
        ],
        ("python", "json"),
    )
    return case


def _assign_case() -> Case:
    case = Case(
        "devsettings/base/assign",
        assign,
        "Assignment to DevicesBaseSettings and GridConnectionSettings (validate_assignment).",
    )
    for model, data, field, value in (
        ("DevicesBaseSettings", BASE, "device_id", "ev1"),
        ("DevicesBaseSettings", BASE, "device_id", 7),
        ("DevicesBaseSettings", BASE, "unknown", 1),
        ("GridConnectionSettings", {}, "import_limit_w", "5000"),
        ("GridConnectionSettings", {}, "import_limit_w", 0),
        ("GridConnectionSettings", GRID, "import_limit_w", None),
        ("GridConnectionSettings", GRID, "export_limit_w", math.inf),
        ("GridConnectionSettings", GRID, "import_limit_penalty_eur_per_kwh", -1),
    ):
        case.call(f"{model} {field}={value!r}", model, encode(data), field, encode(value))
    return case


def _dump_case() -> Case:
    case = Case(
        "devsettings/base/dump",
        dump,
        "model_dump and model_dump_json of DevicesBaseSettings and GridConnectionSettings "
        "with the options of the configuration.",
    )
    options: list[dict[str, Any]] = [
        {},
        {"mode": "json"},
        {"exclude_unset": True},
        {"exclude_defaults": True},
        {"exclude_none": True},
        {"indent": 2},
    ]
    for index, (model, data) in enumerate(
        (
            ("DevicesBaseSettings", BASE),
            ("GridConnectionSettings", {}),
            ("GridConnectionSettings", GRID),
            ("GridConnectionSettings", {"import_limit_w": 3, "export_limit_w": None}),
        )
    ):
        for option in options:
            case.call(f"{model} #{index} {option!r}", model, encode(data), option)
    return case


def _describe_case() -> Case:
    case = Case(
        "devsettings/base/describe",
        describe,
        "model_fields of DevicesBaseSettings and GridConnectionSettings: defaults, the "
        "factory of the device id, json_schema_extra, constraints by their effect elsewhere.",
    )
    for model in REGISTRY.models:
        case.call(model, model)
    return case


def _device_default_id_case() -> Case:
    case = Case(
        "devsettings/base/device_default_id_shape",
        device_default_id_shape,
        "device_default_id draws from the OS: length 10, ASCII letters and digits, distinct.",
    )
    case.call("200 ids", 200)
    return case


def _device_default_id_bytes_case() -> Case:
    case = Case(
        "devsettings/base/device_default_id_bytes",
        device_default_id_bytes,
        "device_default_id from fixed bytes of os.urandom: the top six bits pick a letter, "
        "62 and above are drawn again, an OSError of the source propagates.",
    )
    case.call("byte 128", [128] + [0] * 9)
    case.call("every byte", list(range(256)))
    case.call("rejected", list(range(248, 256)) + list(range(0, 256, 25)))
    case.call("top of the alphabet", [244, 245, 246, 247, 4, 8, 100, 200, 252, 1, 2, 3])
    case.call("exhausted", [0, 4, 8])
    case.call("exhausted while rejecting", [0] * 9 + [255, 248])
    case.call("no bytes", [])
    return case


def record() -> list[Case]:
    """Record the cases of the base and grid settings."""
    return [
        _validate_case(),
        _assign_case(),
        _dump_case(),
        _describe_case(),
        _device_default_id_case(),
        _device_default_id_bytes_case(),
    ]
