"""Golden cases of Python's ``json`` as ``PydanticBaseModel`` uses it.

``PydanticBaseModel.model_dump_json`` is ``json.dumps(model_dump(...), indent=indent,
default=str)`` and ``from_json`` is ``model_validate(json.loads(text))``: not pydantic's JSON
but the standard library's (the C encoder and scanner of CPython 3.13). These cases record
both on the values a model dump holds, so that ``rust/crates/eos-coremodel`` can reproduce
them apart from any model: separators, indentation, ``ensure_ascii`` escapes, the text of
floats, ints and keys, ``default=str`` for other objects; and the reader's values and
``JSONDecodeError`` messages with their positions.

Values are in the tagged form of ``parity/pydanticcodec.py``. A text that decodes to a
``str`` with a lone surrogate, which neither the golden codec nor a Rust ``String`` holds,
is recorded as ``["lone surrogate"]``.
"""

import json
from typing import Any, Optional

from parity.case import Case
from parity.coremodelmodels import ENUMS, MODELS, encode
from parity.pydanticcodec import decode


def json_dumps(data: Any, indent: Optional[int]) -> str:
    """Return ``json.dumps(data, indent=indent, default=str)`` of the decoded ``data``."""
    return json.dumps(decode(data, ENUMS, MODELS), indent=indent, default=str)


def json_loads(text: str) -> Any:
    """Return ``json.loads(text)``, encoded."""
    value = json.loads(text)
    try:
        json.dumps(value, ensure_ascii=False).encode("utf-8")
    except UnicodeEncodeError:
        return ["lone surrogate"]
    return encode(value)


def _dumps_case() -> Case:
    case = Case(
        "coremodel/json/json_dumps",
        json_dumps,
        "json.dumps with default=str and indent None, 0, 2, -1: scalars, floats with their "
        "repr, NaN and infinities, big ints, strings with escapes and non-ASCII characters "
        "(surrogate pairs), nested and empty containers, keys of str, int, float, bool and "
        "None, tuple keys refused, sets, bytes, enums and models through str.",
    )
    values: list[tuple[str, Any]] = [
        ("none", None),
        ("true", True),
        ("false", False),
        ("int", 42),
        ("negative int", -7),
        ("big int", ["int", "123456789012345678901234567890"]),
        ("float", 0.1),
        ("float exponent", 1e22),
        ("float small", 5e-324),
        ("float negative zero", -0.0),
        ("float integral", 3.0),
        ("nan", float("nan")),
        ("inf", float("inf")),
        ("negative inf", float("-inf")),
        ("str", "plain"),
        ("str escapes", 'q"b\\s/\b\f\n\r\t\x00\x1f\x7f'),
        ("str latin-1", "café"),
        ("str bmp", "€￿"),
        ("str astral", "\U0001f600\U0010ffff"),
        ("list", ["list", 1, "a", None, 2.5]),
        ("tuple", ["tuple", 1, ["tuple"]]),
        ("empty list", ["list"]),
        ("empty dict", {}),
        ("dict", {"b": 1, "a": ["list", {"c": {}}]}),
        ("nested empty", {"a": ["list", ["list"], {}]}),
        ("int keys", ["dict", [1, "a"], [-2, "b"], [["int", "99999999999999999999"], "c"]]),
        (
            "float keys",
            [
                "dict",
                [0.5, 1],
                [float("nan"), 2],
                [float("inf"), 3],
                [float("-inf"), 4],
                [1e100, 5],
            ],
        ),
        ("bool and none keys", ["dict", [True, 1], [False, 2], [None, 3]]),
        ("str enum key", ["dict", [["enum", "Color", "RED"], 1]]),
        ("tuple key", ["dict", [["tuple", 1], 2]]),
        ("set", ["set", 3, 1, 2]),
        ("empty set", ["set"]),
        ("frozenset", ["frozenset", 1]),
        ("bytes", b"a'b\x00"),
        ("str enum", ["enum", "Color", "GREEN"]),
        ("plain enum", ["enum", "Level", "HIGH"]),
        ("model", ["model", "Item", {"name": "n", "value": 1, "tags": ["list"]}, [], None]),
        ("str in list", ["list", ["set", 1], b"x"]),
    ]
    for label, value in values:
        for indent in (None, 0, 2, -1):
            case.call(f"{label}, indent {indent}", value, indent)
    case.call("deep, indent 1", {"a": ["list", {"b": ["list", 1, ["list", 2, {"c": None}]]}]}, 1)
    return case


def _loads_case() -> Case:
    case = Case(
        "coremodel/json/json_loads",
        json_loads,
        "json.loads: every kind of value, numbers as int (any size) or float (correctly "
        "rounded), NaN and Infinity, escapes and surrogate pairs, white space, duplicate "
        "keys (the last value at the first place), and every JSONDecodeError with its line, "
        "column and position, also after new lines and non-ASCII characters.",
    )
    texts = [
        "null",
        "true",
        "false",
        "0",
        "-0",
        "-0.0",
        "123",
        "-123",
        "123456789012345678901234567890",
        "1.5",
        "0.1",
        "1e3",
        "1E-3",
        "1e+3",
        "2.5e-324",
        "1e400",
        "-1e400",
        "1.7976931348623157e308",
        "0.30000000000000004",
        "NaN",
        "Infinity",
        "-Infinity",
        '"text"',
        '"\\"\\\\\\/\\b\\f\\n\\r\\t"',
        '"\\u00e9\\u20AC"',
        '"\\ud83d\\ude00"',
        '"\\ud800"',
        '"\\udc00x"',
        '"\\ud800\\u0041"',
        '"café € \U0001f600"',
        "[]",
        "[1, [2, [3]], {}]",
        "{}",
        '{"a": 1, "b": [true, null]}',
        '{"a": 1, "b": 2, "a": 3}',
        ' \t\n\r {"a" : 1 } \n',
        '{"a":{"b":{"c":{"d":[1,2,{"e":"f"}]}}}}',
        "[" * 300 + "]" * 300,
        "",
        " ",
        "x",
        "[",
        "]",
        "{",
        "}",
        "[1,]",
        "[1 2]",
        "[1,,2]",
        "[,1]",
        "{,}",
        '{"a":1,}',
        '{"a" 1}',
        '{"a":}',
        '{"a":1 "b":2}',
        "{1:2}",
        "{'a': 1}",
        '{"a":1',
        "[1",
        '"abc',
        '"a\\',
        '"\\x"',
        '"\\u12"',
        '"\\u12g4"',
        '"\\uD800\\u12"',
        '"a\tb"',
        '"a\nb"',
        '"\x1f"',
        "-",
        "-x",
        "01",
        "00",
        "1.",
        ".5",
        "1e",
        "1.5e+",
        "+1",
        "tru",
        "nul",
        "nan",
        "-Inf",
        "Infinity1",
        "1 2",
        "{} x",
        '﻿{"a": 1}',
        "[1,\n 2,\n x]",
        '{"é": 1, x}',
        '"\U0001f600" [',
        "  1",
        "1 ",
        "1" * 4301,
    ]
    for index, text in enumerate(texts):
        case.call(f"text {index}: {text[:40]!r}", text)
    return case


def record() -> list[Case]:
    """Record the cases of json.dumps and json.loads."""
    return [_dumps_case(), _loads_case()]
