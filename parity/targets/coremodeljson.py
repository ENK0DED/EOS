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
import random
from typing import Any, Optional

from parity.case import Case
from parity.coremodelmodels import ENUMS, MODELS, encode
from parity.pydanticcodec import decode


def json_dumps(data: Any, indent: Optional[int]) -> str:
    """Return ``json.dumps(data, indent=indent, default=str)`` of the decoded ``data``."""
    return json.dumps(decode(data, ENUMS, MODELS), indent=indent, default=str)


_DEFAULTS: dict[str, Any] = {
    "none": None,
    "str": str,
    "identity": lambda value: value,
    "wrap": lambda value: [value],
}


def json_dumps_options(data: Any, options: dict[str, Any]) -> str:
    """Return ``json.dumps(data, **options)`` of the decoded ``data``.

    ``separators`` is given as a list of two str; ``default`` names a function of
    ``_DEFAULTS``: ``none`` (no default), ``str``, ``identity`` (returns its argument) and
    ``wrap`` (returns a new list holding its argument).
    """
    keywords = dict(options)
    if "separators" in keywords:
        keywords["separators"] = tuple(keywords["separators"])
    if "default" in keywords:
        keywords["default"] = _DEFAULTS[keywords["default"]]
    return json.dumps(decode(data, ENUMS, MODELS), **keywords)


def json_dumps_nested(depth: int, kind: str, leaf: str) -> str:
    """Return ``json.dumps`` of ``depth`` nested lists (``[x]``) or dicts (``{"a": x}``).

    The innermost value is ``0`` (``leaf`` "int") or an empty list or dict (``leaf``
    "empty"), so that the number of open containers is ``depth`` or ``depth + 1``. The
    value is built here: its depth is beyond what a golden file can hold.
    """
    value: Any = 0 if leaf == "int" else ([] if kind == "list" else {})
    for _ in range(depth):
        value = [value] if kind == "list" else {"a": value}
    return json.dumps(value)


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


def _options_case() -> Case:
    case = Case(
        "coremodel/json/json_dumps_options",
        json_dumps_options,
        "json.dumps with each keyword alone (indent as int and str, separators, sort_keys "
        "with keys that compare and keys that do not, ensure_ascii, skipkeys, allow_nan, "
        "check_circular, default) and in the combinations the call sites of EOS use.",
    )
    data: dict[str, Any] = {
        "b": 1,
        "a": ["list", 1, 2.5, None, "é€\U0001f600"],
        "c": {"z": True, "y": {}, "x": ["list"]},
    }
    numbers = ["dict", [2, "two"], [1.5, "one and a half"], [True, "true"], [-1, "minus"]]
    many_mixed = ["dict", *([f"k{i:02d}", i] for i in range(40)), *([i, i] for i in range(30))]
    many = {f"k{(i * 37) % 70:02d}": i for i in range(70)}
    nan = float("nan")
    calls: list[tuple[str, Any, dict[str, Any]]] = [
        ("indent 4", data, {"indent": 4}),
        ("indent tab", data, {"indent": "\t"}),
        ("indent empty text", data, {"indent": ""}),
        ("indent text", ["list", 1, ["list", 2]], {"indent": "ab"}),
        ("compact separators", data, {"separators": [",", ":"]}),
        ("spaced separators", data, {"separators": [" , ", " : "]}),
        ("separators with indent", data, {"indent": 2, "separators": [",", ": "]}),
        ("sort keys", data, {"sort_keys": True}),
        ("sort keys numbers", numbers, {"sort_keys": True}),
        ("sort keys mixed", ["dict", ["s", 1], [2, 4]], {"sort_keys": True}),
        ("sort keys mixed reversed", ["dict", [2, 4], ["s", 1]], {"sort_keys": True}),
        ("sort keys none", ["dict", [1, 1], [None, 2]], {"sort_keys": True}),
        ("sort keys nan", ["dict", [nan, 1], [1.0, 2], [0.5, 3]], {"sort_keys": True}),
        ("sort keys many", many, {"sort_keys": True}),
        ("sort keys many mixed", many_mixed, {"sort_keys": True}),
        (
            "sort keys nested",
            {"b": {"z": 1, "a": 2}, "a": ["list", {"d": 1, "c": 2}]},
            {"sort_keys": True},
        ),
        (
            "sort keys skipped",
            ["dict", ["b", 1], [["tuple", 1], 2], ["a", 3]],
            {"sort_keys": True, "skipkeys": True},
        ),
        ("no ascii", data, {"ensure_ascii": False}),
        ("no ascii escapes", 'q"\x00\x1f\x7f\u2028', {"ensure_ascii": False}),
        (
            "skip keys",
            ["dict", ["a", 1], [["tuple", 1, 2], 2], [b"x", 3], ["b", 4]],
            {"skipkeys": True},
        ),
        ("skip keys none skipped", ["dict", [1, 1], [None, 2]], {"skipkeys": True}),
        (
            "skip keys all skipped indent",
            ["list", ["dict", [["tuple", 1], 2]], 1],
            {"skipkeys": True, "indent": 2},
        ),
        ("tuple key not skipped", ["dict", [["tuple", 1], 2]], {"skipkeys": False}),
        ("no nan", ["list", 1.0, nan], {"allow_nan": False}),
        ("no inf", {"a": float("inf")}, {"allow_nan": False}),
        ("no negative inf", float("-inf"), {"allow_nan": False}),
        ("no nan key", ["dict", [nan, 1]], {"allow_nan": False}),
        ("no nan finite", ["list", 1.5, -0.0, 1e300], {"allow_nan": False}),
        ("default none", ["list", b"x"], {"default": "none"}),
        ("default str", ["list", b"x", ["set", 1]], {"default": "str"}),
        ("default identity", b"\x00\xff", {"default": "identity"}),
        ("default identity nested", ["list", 1, {"a": b"x"}], {"default": "identity"}),
        ("default wrap", b"x", {"default": "wrap"}),
        ("default identity unchecked", b"x", {"default": "identity", "check_circular": False}),
        ("unchecked", data, {"check_circular": False}),
        # The call sites of EOS outside server/dash.
        ("config save", data, {"indent": 4, "sort_keys": True, "ensure_ascii": False}),
        ("config migrate", data, {"indent": 4, "ensure_ascii": False}),
        (
            "prediction key",
            ["dict", ["b", b"x"], ["a", ["set", 2]]],
            {"sort_keys": True, "default": "str"},
        ),
        ("adapt store", data, {"allow_nan": False, "separators": [",", ":"]}),
        ("adapt store nan", {"a": nan}, {"allow_nan": False, "separators": [",", ":"]}),
        ("residual archive", data, {"allow_nan": False}),
        ("thermal absences", data, {"indent": 1}),
        ("cache", data, {"indent": 4}),
        ("data records", ["list", b"x", 1], {"default": "str"}),
    ]
    calls.extend(_sort_order_calls())
    for label, value, options in calls:
        case.call(label, value, options)
    return case


def _sort_order_calls() -> list[tuple[str, Any, dict[str, Any]]]:
    """Return calls whose result depends on the comparisons ``list.sort`` makes.

    NaN compares false both ways, so the place of each NaN key after the sort follows from
    the runs, merges and gallops of the algorithm, not from the keys alone. Keys
    ``(i, "s")`` and ``(i, 0)`` (left out by ``skipkeys`` once sorted) compare by ``i``
    but raise ``TypeError`` for the same ``i``, naming the left operand's type first: the
    first such pair the algorithm compares, and its order, decide the message.
    """
    rng = random.Random(20261212)  # noqa: S311 (seeded test data)
    calls: list[tuple[str, Any, dict[str, Any]]] = []
    for count in (40, 300):
        values = rng.sample(range(100_000), count)
        keys = [float("nan") if rng.random() < 0.15 else value / 8 for value in values]
        # Ascending and descending stretches make natural runs, so that merges happen.
        keys[count // 4 : count // 2] = sorted(keys[count // 4 : count // 2], key=_nan_last)
        keys[count // 2 : 3 * count // 4] = sorted(
            keys[count // 2 : 3 * count // 4], key=_nan_last, reverse=True
        )
        data = ["dict", *([key, position] for position, key in enumerate(keys))]
        calls.append((f"sort keys nan order {count}", data, {"sort_keys": True}))
    for seed in range(2):
        # Two ascending runs of 400 whose values interleave in streaks of 5 to 9, so that
        # merging them enters and leaves the galloping mode (`MIN_GALLOP` is 7).
        rng = random.Random(100 + seed)  # noqa: S311 (seeded test data)
        first: list[float] = []
        second: list[float] = []
        value = 0.0
        while len(first) < 400 or len(second) < 400:
            target = first if (len(first) <= len(second)) == (rng.random() < 0.5) else second
            for _ in range(rng.randint(5, 9)):
                value += 1 + rng.randrange(4)
                target.append(float("nan") if rng.random() < 0.05 else value)
        keys = first[:400] + second[:400]
        data = ["dict", *([key, position] for position, key in enumerate(keys))]
        calls.append((f"sort keys nan gallop {seed}", data, {"sort_keys": True}))
    for seed in range(4):
        calls.append((f"sort keys runs {seed}", _runs(seed), {"sort_keys": True, "skipkeys": True}))
    for seed in range(3):
        rng = random.Random(seed)  # noqa: S311 (seeded test data)
        tuples: list[Any] = [["tuple", i, "s"] for i in range(150)]
        tuples += [["tuple", i, 0] for i in range(150)]
        rng.shuffle(tuples)
        if seed % 2:
            tuples.sort(key=lambda key: key[1])
        data = ["dict", *([key, position] for position, key in enumerate(tuples))]
        options = {"sort_keys": True, "skipkeys": True}
        calls.append((f"sort keys order error {seed}", data, options))
    return calls


def _runs(seed: int) -> list[Any]:
    """Return a dict of three to six sorted runs of keys ``(i, tag)``, tags ``"s"`` and ``0``.

    The runs take turns with the tag, and a few ``i`` occur in two runs of different tags:
    comparing those two keys raises ``TypeError``. Which runs ``list.sort`` merges first
    (``powerloop``, ``merge_force_collapse``) and which keys galloping skips (``MIN_GALLOP``)
    decide whether such a pair is compared, and which comes first in the message.
    """
    rng = random.Random(1000 + seed)  # noqa: S311 (seeded test data)
    lengths = [rng.randint(40, 260) for _ in range(rng.randint(3, 6))]
    values = rng.sample(range(100_000), sum(lengths))
    runs: list[list[int]] = []
    for length in lengths:
        runs.append(sorted(values[:length]))
        values = values[length:]
    for _ in range(rng.randint(1, 3)):
        first, second = rng.sample(range(len(runs)), 2)
        if (first - second) % 2:
            shared = rng.choice(runs[first])
            runs[second][rng.randrange(len(runs[second]))] = shared
            runs[second] = sorted(set(runs[second]))
    keys = [
        ["tuple", i, "s" if index % 2 == 0 else 0] for index, run in enumerate(runs) for i in run
    ]
    return ["dict", *([key, position] for position, key in enumerate(keys))]


def _nan_last(value: float) -> float:
    """Return a sort key that puts NaN after every number."""
    return float("inf") if value != value else value


def list_sort_trace(values: list[int]) -> dict[str, list[int]]:
    """Return the comparisons ``list.sort`` makes on ``values`` and the order it leaves.

    The items are objects whose ``__lt__`` logs ``left * len(values) + right`` (their
    indices in ``values``) before it compares their values: ``comparisons`` is the log in
    call order, ``order`` the indices after the sort.
    """
    log: list[int] = []
    count = len(values)

    class Logged:
        """An int of ``values`` that logs its comparisons."""

        def __init__(self, value: int, index: int) -> None:
            self.value = value
            self.index = index

        def __lt__(self, other: "Logged") -> bool:
            log.append(self.index * count + other.index)
            return self.value < other.value

    items = [Logged(value, index) for index, value in enumerate(values)]
    items.sort()
    return {"comparisons": log, "order": [item.index for item in items]}


def list_sort_raising(values: list[int], stop: int) -> dict[str, Any]:
    """Return what ``list.sort`` leaves in the list when its ``stop``-th comparison raises.

    The items are objects whose ``__lt__`` counts its calls and raises
    ``ValueError("stop")`` at the ``stop``-th (never for 0) before it compares their values.
    ``order`` is the indices of the items in the list after ``sort`` returned or raised:
    the run reversals and insertions done before the error stay, a merge copies its
    temporary run back. ``compared`` is the number of calls, ``error`` the message.
    """
    calls = 0

    class Counted:
        """An int of ``values`` whose ``__lt__`` raises at the ``stop``-th call."""

        def __init__(self, value: int, index: int) -> None:
            self.value = value
            self.index = index

        def __lt__(self, other: "Counted") -> bool:
            nonlocal calls
            calls += 1
            if calls == stop:
                raise ValueError("stop")
            return self.value < other.value

    items = [Counted(value, index) for index, value in enumerate(values)]
    error: Optional[str] = None
    try:
        items.sort()
    except ValueError as exc:
        error = str(exc)
    return {"compared": calls, "error": error, "order": [item.index for item in items]}


def _comparisons(values: list[int]) -> int:
    """Return the number of comparisons ``list.sort`` makes on ``values``."""
    return len(list_sort_trace(values)["comparisons"])


def _raising_case() -> Case:
    case = Case(
        "coremodel/json/list_sort_raising",
        list_sort_raising,
        "The list list.sort leaves when a comparison raises, at evenly spaced and random "
        "comparisons of lists that reach count_run (reversed runs, equal stretches), "
        "binarysort, merge_lo and merge_hi in and out of galloping, and the run stack.",
    )
    case.call("five keys, fifth comparison", [3, 2, 1, 4, 0], 5)
    rng = random.Random(20261214)  # noqa: S311 (seeded test data)
    shapes: list[tuple[str, list[int]]] = []
    for count in (2, 3, 7, 31, 64, 65, 129, 257):
        for modulus in (3, 9999):
            shapes.append(
                (f"random {count} mod {modulus}", [rng.randrange(modulus) for _ in range(count)])
            )
    for count in (130, 300):
        values = [rng.randrange(20) for _ in range(count)]
        for start in range(0, count, 48):
            values[start : start + 48] = sorted(
                values[start : start + 48], reverse=bool(start % 96)
            )
        shapes.append((f"runs of 48, {count}", values))
    for count, ratio in ((300, 1), (400, 3)):
        # Two ascending runs of interleaved streaks: merge_lo for runs of equal length,
        # merge_hi when the first is the longer, both entering and leaving galloping.
        first: list[int] = []
        second: list[int] = []
        value = 0
        while len(first) < count * ratio // (ratio + 1) or len(second) < count // (ratio + 1):
            target = first if rng.random() < ratio / (ratio + 1) else second
            for _ in range(rng.randint(1, 10)):
                value += rng.randint(0, 2)
                target.append(value)
        values = first[: count * ratio // (ratio + 1)] + second[: count // (ratio + 1)]
        shapes.append((f"interleaved runs {count} ratio {ratio}", values))
    plateaus = [value for value in range(40, 0, -1) for _ in range(rng.randint(1, 3))]
    shapes.append(("descending plateaus", plateaus + [rng.randrange(40) for _ in range(30)]))
    for label, values in shapes:
        total = _comparisons(values)
        stops = {round(total * part / 8) for part in range(1, 9)}
        stops |= {rng.randint(1, max(1, total)) for _ in range(4)}
        for stop in sorted(stop for stop in stops if stop > 0):
            case.call(f"{label}, comparison {stop} of {total}", values, stop)
    return case


def _sort_case() -> Case:
    case = Case(
        "coremodel/json/list_sort_trace",
        list_sort_trace,
        "The comparisons list.sort makes, in order, on lists that exercise each part of "
        "its merge sort: short lists, equal and descending runs (count_run), runs shorter "
        "than minrun (binarysort), long interleaved runs (merge_lo, merge_hi, galloping "
        "and MIN_GALLOP), and many runs of unequal length (powerloop, "
        "merge_force_collapse).",
    )
    rng = random.Random(20261213)  # noqa: S311 (seeded test data)
    for count in (0, 1, 2, 3, 5, 63, 64, 65, 200):
        case.call(f"random {count}", [rng.randrange(count + 1) for _ in range(count)])
    case.call("few values 600", [rng.randrange(8) for _ in range(600)])
    plateaus = [value for value in range(60, 0, -1) for _ in range(rng.randint(1, 4))]
    case.call("descending plateaus", plateaus + [rng.randrange(60) for _ in range(40)])
    for seed in range(3):
        first: list[int] = []
        second: list[int] = []
        value = 0
        while len(first) < 300 or len(second) < 300:
            target = first if rng.random() < 0.5 else second
            for _ in range(rng.randint(1, 3) if seed == 0 else rng.randint(4, 12)):
                value += rng.randint(0, 2)
                target.append(value)
        if seed == 2:
            first, second = second[:500], first[:300]
        case.call(f"interleaved runs {seed}", first + second)
    for seed in range(3):
        runs: list[int] = []
        for _ in range(rng.randint(8, 14)):
            run = sorted(rng.randrange(5000) for _ in range(rng.choice((20, 70, 150, 300))))
            runs += run if rng.random() < 0.7 else run[::-1]
        case.call(f"many runs {seed}", runs)
    # Run lengths after which merge_force_collapse merges the second and third last runs
    # first (the third last is shorter than the last).
    for lengths in ((500, 500, 100, 300, 200), (500, 64, 500, 200, 70, 300)):
        runs = []
        for length in lengths:
            runs += sorted(rng.sample(range(100_000), length))
        case.call(f"force collapse {'-'.join(map(str, lengths))}", runs)
    return case


def _nested_case() -> Case:
    case = Case(
        "coremodel/json/json_dumps_nested",
        json_dumps_nested,
        "json.dumps of nested lists and dicts beyond the default recursion limit of Python "
        "(1000): the C encoder counts open containers against the C stack limit, not "
        "sys.getrecursionlimit().",
    )
    for depth in (999, 1000, 1001, 2000):
        for kind in ("list", "dict"):
            for leaf in ("int", "empty"):
                case.call(f"{depth} {kind} {leaf}", depth, kind, leaf)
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
        "[" * 100 + "]" * 100,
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
        '{"a":"\\ud800","a":1}',
        '{"a":"\\ud800","b":1}',
        '{"\\ud800":1}',
        '{"\\ud800":1,"\\ud800":2}',
        '["\\udc00", 1]',
        '[{"a": ["\\ud800"]}]',
        '{"a": {"b": "\\ud800"}, "a": 2}',
        '"\\ud800" x',
        '["\\ud800", ]',
        "[" * 20000,
        '{"a":' * 20000,
    ]
    for index, text in enumerate(texts):
        case.call(f"text {index}: {text[:40]!r}", text)
    return case


def record() -> list[Case]:
    """Record the cases of json.dumps and json.loads."""
    return [
        _dumps_case(),
        _options_case(),
        _sort_case(),
        _raising_case(),
        _nested_case(),
        _loads_case(),
    ]
