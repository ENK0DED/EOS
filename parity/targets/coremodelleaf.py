"""Golden cases of the small modules next to ``core/pydantic.py``.

``core/types.py`` (literal aliases), ``core/decorators.py`` (``classproperty``),
``utils/stringutil.py`` (``str2bool``) and ``utils/utils.py`` (``NumpyEncoder``), as
``rust/crates/eos-coremodel`` ports them. ``UtilsCommonSettings`` of ``utils/utils.py`` is
a ``SettingsBaseModel`` of ``config/configabc.py`` and not part of this port.
"""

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


def record() -> list[Case]:
    """Record the cases of the small modules."""
    return [_str2bool_case(), _types_case(), _classproperty_case(), *_numpy_cases()]
