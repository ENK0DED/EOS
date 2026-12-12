"""Golden cases of the small modules next to ``core/pydantic.py``.

``core/types.py`` (literal aliases), ``core/decorators.py`` (``classproperty``),
``utils/stringutil.py`` (``str2bool``) and ``utils/utils.py`` (``NumpyEncoder``), as
``rust/crates/eos-coremodel`` ports them. ``UtilsCommonSettings`` of ``utils/utils.py`` is
a ``SettingsBaseModel`` of ``config/configabc.py`` and not part of this port.
"""

import json
from typing import Any, get_args

import numpy as np

from akkudoktoreos.core import types
from akkudoktoreos.core.decorators import classproperty
from akkudoktoreos.utils.stringutil import str2bool
from akkudoktoreos.utils.utils import NumpyEncoder
from parity.case import Case


def literal_values(alias: str) -> list[str]:
    """Return ``get_args`` of the alias of ``core/types.py`` named ``alias``."""
    return list(get_args(getattr(types, alias)))


class _Owner:
    """A class with a class property."""

    base = 21

    @classproperty
    def doubled(cls) -> int:
        """Twice the base."""
        return cls.base * 2


class _Child(_Owner):
    base = 5


def classproperty_get(owner: str, defined: bool) -> Any:
    """Return ``classproperty.__get__``: through a class, an instance, or no owner.

    ``owner`` is ``class`` (``_Owner.doubled``), ``child`` (``_Child.doubled``),
    ``instance`` (``_Owner().doubled``) or ``none`` (``__get__(None, None)``, which returns
    the descriptor; recorded as ``"descriptor"``). ``defined`` False sets ``fget`` to None.
    """
    descriptor = _Owner.__dict__["doubled"]
    if not defined:
        descriptor = classproperty(None)  # type: ignore[arg-type]
    if owner == "none":
        result = descriptor.__get__(None, None)
        return "descriptor" if result is descriptor else result
    if owner == "instance":
        return descriptor.__get__(_Owner(), _Owner)
    return descriptor.__get__(None, _Child if owner == "child" else _Owner)


def numpy_text(dtype: str, value: Any) -> list[str]:
    """Return ``[str(scalar), repr(scalar)]`` of ``np.dtype(dtype).type(value)``."""
    scalar = np.dtype(dtype).type(value)
    return [str(scalar), repr(scalar)]


def numpy_text_each(values: np.ndarray) -> list[list[str]]:
    """Return ``[str(scalar), repr(scalar)]`` of each scalar of the array ``values``."""
    return [[str(scalar), repr(scalar)] for scalar in values]


def numpy_json(place: str, dtype: str, value: Any, encoder: str) -> str:
    """Return the JSON text of a numpy scalar as a value, a dict key or the whole data.

    ``place`` is ``top`` (the scalar), ``value`` (``{"k": scalar}``) or ``key``
    (``{scalar: 1}``); ``encoder`` is ``numpy`` (``NumpyEncoder.dumps``) or ``str``
    (``json.dumps(..., default=str)``).
    """
    scalar = np.dtype(dtype).type(value)
    data: Any = {"top": scalar, "value": {"k": scalar}, "key": {scalar: 1}}[place]
    if encoder == "numpy":
        return NumpyEncoder.dumps(data)
    return json.dumps(data, default=str)


def _str2bool_case() -> Case:
    case = Case(
        "coremodel/leaf/str2bool",
        str2bool,
        "str2bool: every accepted text in several cases, white space (Unicode too) around, "
        "booleans, and refused values with the str of the value in the message.",
    )
    values: list[Any] = [
        True,
        False,
        "yes",
        "Y",
        "TRUE",
        "t",
        "1",
        "On",
        "no",
        "N",
        "False",
        "f",
        "0",
        "OFF",
        " yes ",
        "\tno\n",
        "　on ",
        "\x1coff\x1f",
        "\u0085y ",
        "İ",
        "YEṠ",
        "",
        " ",
        "maybe",
        "ye s",
        "2",
        "truee",
        "Ⅰ",
        1,
        0,
        1.0,
        None,
        ["no"],
        b"yes",
        np.int8(1),
        np.int64(0),
        np.float64(1.0),
        np.float32(0.5),
        np.bool_(True),
        np.uint8(255),
    ]
    for index, value in enumerate(values):
        case.call(f"value {index}: {value!r}", value)
    return case


def _types_case() -> Case:
    case = Case(
        "coremodel/leaf/literal_values",
        literal_values,
        "The members of the literal aliases FillMethod, ResampleMethod and BoundaryMode.",
    )
    for alias in ("FillMethod", "ResampleMethod", "BoundaryMode"):
        case.call(alias, alias)
    return case


def _classproperty_case() -> Case:
    case = Case(
        "coremodel/leaf/classproperty_get",
        classproperty_get,
        "classproperty.__get__ through a class, a subclass, an instance and without owner, "
        "and with fget None (RuntimeError).",
    )
    for owner in ("class", "child", "instance", "none"):
        for defined in (True, False):
            case.call(f"{owner}, defined {defined}", owner, defined)
    return case


def _numpy_cases() -> list[Case]:
    convert = Case(
        "coremodel/leaf/convert_numpy",
        NumpyEncoder.convert_numpy,
        "NumpyEncoder.convert_numpy: arrays to lists (NaN items of the top level to None), "
        "numpy scalars to Python values, other objects unchanged.",
    )
    objects: list[tuple[str, Any]] = [
        ("float array", np.array([1.5, np.nan, -0.0, np.inf])),
        ("int array", np.array([1, -2, 3], dtype=np.int64)),
        ("int32 array", np.array([7, 8], dtype=np.int32)),
        ("bool array", np.array([True, False])),
        ("float32 array", np.array([0.1, np.nan], dtype=np.float32)),
        ("2-d array", np.array([[1.0, np.nan], [3.0, 4.0]])),
        ("empty array", np.zeros(0)),
        ("0-d array", np.array(2.5)),
        ("float64 scalar", np.float64(0.25)),
        ("float32 scalar", np.float32(0.1)),
        ("int64 scalar", np.int64(-5)),
        ("bool scalar", np.bool_(True)),
        ("nan scalar", np.float64(np.nan)),
        ("float", 1.5),
        ("str", "x"),
        ("list", [1, 2]),
    ]
    for label, obj in objects:
        convert.call(label, obj)

    dumps = Case(
        "coremodel/leaf/dumps",
        NumpyEncoder.dumps,
        "NumpyEncoder.dumps: json.dumps with the encoder, arrays and numpy scalars nested "
        "in dicts and lists, NaN in a nested array kept as NaN, objects it cannot write.",
    )
    data: list[tuple[str, Any]] = [
        ("plain", {"a": [1, 2.5, None, "x"]}),
        ("array", {"a": np.array([1.0, np.nan])}),
        ("nested", [{"b": np.array([[np.nan, 1.0]])}, np.int64(3)]),
        ("scalars", {"f": np.float32(0.1), "b": np.bool_(False), "i": np.int32(-1)}),
        ("int array", np.array([1, 2], dtype=np.int64)),
        ("bytes", {"a": b"x"}),
        ("nan float", float("nan")),
    ]
    for label, value in data:
        dumps.call(label, value)
    return [convert, dumps]


def _numpy_text_cases() -> list[Case]:
    text = Case(
        "coremodel/leaf/numpy_text",
        numpy_text,
        "str and repr of numpy scalars of every dtype the port holds: shortest digits, "
        "positional or scientific, signed zero, NaN and infinities, integer bounds.",
    )
    values: list[tuple[str, Any]] = [
        ("float64", 0.1),
        ("float64", 1.0),
        ("float64", -0.0),
        ("float64", 1e16),
        ("float64", 9999999999999998.0),
        ("float64", 1e-4),
        ("float64", 9.99e-5),
        ("float64", 1e22),
        ("float64", 5e-324),
        ("float64", 123456789.125),
        ("float64", float("nan")),
        ("float64", float("inf")),
        ("float64", float("-inf")),
        ("float32", 0.1),
        ("float32", 1.0),
        ("float32", -0.0),
        ("float32", 16777216.0),
        ("float32", 1e10),
        ("float32", 1e16),
        ("float32", 1e-4),
        ("float32", 1e-5),
        ("float32", 3.4028234663852886e38),
        ("float32", 1.401298464324817e-45),
        ("float32", 0.3),
        ("float32", 2.5),
        ("float32", float("nan")),
        ("float32", float("-inf")),
        ("int64", -5),
        ("int64", -(2**63)),
        ("int32", 2**31 - 1),
        ("int8", -128),
        ("uint8", 255),
        ("uint64", "18446744073709551615"),
        ("bool", True),
        ("bool", False),
    ]
    for dtype, value in values:
        text.call(f"{dtype} {value!r}", dtype, value)

    each = Case(
        "coremodel/leaf/numpy_text_each",
        numpy_text_each,
        "str and repr of float32 scalars of random bit patterns (NaN, infinities, "
        "subnormals) and of random magnitudes around the switch between positional and "
        "scientific notation, and of float64 scalars of random bit patterns.",
    )
    rng = np.random.default_rng(20261212)
    bits = rng.integers(0, 2**32, 1500, dtype=np.uint64).astype(np.uint32)
    magnitudes = (10.0 ** rng.uniform(-7.0, 9.0, 1500)).astype(np.float32)
    signs = np.where(rng.random(1500) < 0.5, -1, 1).astype(np.float32)
    float32 = np.concatenate([bits.view(np.float32), magnitudes * signs])
    each.sweep("float32", ("values",), float32)
    wide = rng.integers(0, 2**64, 1000, dtype=np.uint64)
    each.sweep("float64", ("values",), wide.view(np.float64))

    encoded = Case(
        "coremodel/leaf/numpy_json",
        numpy_json,
        "numpy scalars in JSON: float64 is a float subclass (written as a float as value "
        "and key, before default), other scalars go to default as values and are refused "
        "as keys with the qualified type name.",
    )
    for place in ("top", "value", "key"):
        for dtype, value in (
            ("float64", 1.25),
            ("float64", float("nan")),
            ("float32", 0.5),
            ("int64", 3),
            ("bool", True),
        ):
            for encoder in ("numpy", "str"):
                encoded.call(f"{place} {dtype} {value!r} {encoder}", place, dtype, value, encoder)
    return [text, each, encoded]


def record() -> list[Case]:
    """Record the cases of the small modules."""
    return [
        _str2bool_case(),
        _types_case(),
        _classproperty_case(),
        *_numpy_cases(),
        *_numpy_text_cases(),
    ]
