"""Tests of the golden case format and of the recording of calls.

Run from the repository root::

    uv run --frozen pytest parity -p no:cacheprovider
"""

import base64
import dataclasses
import json
import math
import struct
from typing import Any, Optional

import numpy as np
import pytest

from parity import codec
from parity.case import Case, function_name


def _bits(value: float) -> str:
    return struct.pack(">d", value).hex()


def _roundtrip(value: Any) -> Any:
    """Encode, write, read and decode a value like a case file does."""
    text = codec.dumps({"format": codec.FORMAT, "value": codec.encode(value)})
    return codec.decode(codec.loads(text)["value"])


@pytest.mark.parametrize(
    "value",
    [
        0.0,
        -0.0,
        1.0,
        0.1,
        5e-324,
        1.7976931348623157e308,
        math.inf,
        -math.inf,
        math.nan,
        struct.unpack(">d", bytes.fromhex("fff8000000000abc"))[0],
        struct.unpack(">d", bytes.fromhex("7ff0000000000001"))[0],
    ],
)
def test_float_keeps_its_bits(value: float) -> None:
    encoded = codec.encode(value)
    assert encoded == {"$f64": _bits(value), "repr": repr(value)}
    assert _bits(_roundtrip(value)) == _bits(value)


def test_numpy_float64_is_a_float() -> None:
    assert codec.encode(np.float64(-0.0)) == {"$f64": "8000000000000000", "repr": "-0.0"}


def test_plain_values_stay_plain_json() -> None:
    value = {"none": None, "flag": True, "count": -3, "text": "ä$", "items": [1, "a", None]}
    assert codec.encode(value) == value
    assert _roundtrip(value) == value
    assert codec.encode(np.int64(7)) == 7 and type(codec.encode(np.int64(7))) is int
    assert codec.encode(np.bool_(True)) is True
    assert _roundtrip((1, (2, 3))) == [1, [2, 3]]


@pytest.mark.parametrize(
    "array",
    [
        np.array([1.5, -0.0, math.nan, math.inf]),
        np.arange(24, dtype=np.float64).reshape(2, 3, 4),
        np.array([[1, -2], [3, 2**62]], dtype=np.int64),
        np.array([True, False, True]),
        np.array([1, 2, 3], dtype=np.int32),
        np.array([1.5, 2.5], dtype=np.float32),
        np.array([0, 255], dtype=np.uint8),
        np.zeros((0, 3)),
        np.array(4.25),
        np.float32(1.5),
    ],
)
def test_array_keeps_type_shape_and_bytes(array: Any) -> None:
    array = np.asarray(array)
    decoded = _roundtrip(array)
    assert decoded.dtype == array.dtype
    assert decoded.shape == array.shape
    assert decoded.tobytes() == array.tobytes()
    assert decoded.flags.writeable


def test_array_is_stored_little_endian_in_c_order() -> None:
    big_endian = np.array([[1.0, 2.0], [3.0, 4.0]], dtype=">f8")
    fortran = np.asfortranarray(np.array([[1.0, 2.0], [3.0, 4.0]]))
    view = np.arange(8, dtype=np.float64)[::2]
    plain = np.array([[1.0, 2.0], [3.0, 4.0]])
    assert codec.encode(big_endian) == codec.encode(plain)
    assert codec.encode(fortran) == codec.encode(plain)
    assert codec.encode(big_endian)["$nd"]["dtype"] == "<f8"
    assert _roundtrip(view).tolist() == [0.0, 2.0, 4.0, 6.0]


def test_large_arrays_are_compressed_only_if_that_helps() -> None:
    zeros = codec.encode(np.zeros(1000))["$nd"]
    assert "zlib" in zeros and "b64" not in zeros
    noise = np.frombuffer(np.random.default_rng(1).bytes(8000), dtype=np.float64)
    random = codec.encode(noise)["$nd"]
    assert "b64" in random and "zlib" not in random
    small = codec.encode(np.zeros(4))["$nd"]
    assert "b64" in small
    assert _roundtrip(np.zeros(1000)).tolist() == [0.0] * 1000


def test_bytes_and_dataclasses() -> None:
    @dataclasses.dataclass(frozen=True)
    class Params:
        power_w: float
        curve: Optional[tuple[tuple[float, float], ...]] = None
        values: Any = None

    assert _roundtrip(b"\x00\x01\xff") == b"\x00\x01\xff"
    decoded = _roundtrip(Params(5.0, ((0.0, 0.5),), np.array([1, 2])))
    assert decoded["power_w"] == 5.0 and decoded["curve"] == [[0.0, 0.5]]
    assert decoded["values"].tolist() == [1, 2]


@pytest.mark.parametrize(
    ("value", "error"),
    [
        (2**63, ValueError),
        ({1: "a"}, TypeError),
        ({"$f64": "a"}, ValueError),
        ({"$shared": "s0"}, ValueError),
        (np.array([1, "a"], dtype=object), TypeError),
        (np.array([1 + 2j]), TypeError),
        (object(), TypeError),
        ({1, 2}, TypeError),
    ],
)
def test_unsupported_values_are_rejected(value: Any, error: type[Exception]) -> None:
    with pytest.raises(error):
        codec.encode(value)


def test_malformed_values_are_rejected() -> None:
    with pytest.raises(ValueError, match="16 hex digits"):
        codec.decode({"$f64": "3ff0"})
    with pytest.raises(ValueError, match="has 8 bytes"):
        codec.decode({"$nd": {"dtype": "<f8", "shape": [2], "b64": "AAAAAAAA8D8="}})
    with pytest.raises(ValueError, match="not supported"):
        codec.decode({"$nd": {"dtype": "<c16", "shape": [0], "b64": ""}})
    with pytest.raises(ValueError, match="not in the case"):
        codec.decode({"$shared": "s0"})
    with pytest.raises(ValueError, match="not a golden case"):
        codec.loads('{"format": "something else"}')


def test_dumps_has_a_fixed_layout() -> None:
    document = {
        "format": codec.FORMAT,
        "calls": [{"label": "a", "args": {"x": codec.encode(0.5), "n": [1, 2]}, "empty": {}}],
    }
    assert codec.dumps(document) == (
        "{\n"
        ' "format": "eos-golden/1",\n'
        ' "calls": [\n'
        "  {\n"
        '   "label": "a",\n'
        '   "args": {\n'
        '    "x": {"$f64": "3fe0000000000000", "repr": "0.5"},\n'
        '    "n": [1, 2]\n'
        "   },\n"
        '   "empty": {}\n'
        "  }\n"
        " ]\n"
        "}\n"
    )
    assert json.loads(codec.dumps(document)) == document
    assert codec.dumps({"text": "ä"}) == '{\n "text": "\\u00e4"\n}\n'


def test_repeated_arrays_are_shared() -> None:
    table = np.random.default_rng(2).random(16)
    other = np.random.default_rng(3).random(16)
    calls = [
        {"args": {"table": codec.encode(table), "x": codec.encode(1.0)}},
        {"args": {"table": codec.encode(table), "other": codec.encode(other)}},
        {"args": {"tiny": codec.encode(np.zeros(1))}, "result": codec.encode(np.zeros(1))},
    ]
    document = codec.share({"format": codec.FORMAT, "calls": calls})
    assert list(document) == ["format", "shared", "calls"]
    assert document["shared"] == {"s0": codec.encode(table)}
    assert document["calls"][0]["args"]["table"] == {"$shared": "s0"}
    assert document["calls"][1]["args"]["other"] == codec.encode(other)
    # Short values are not worth a reference.
    assert document["calls"][2]["args"]["tiny"] == codec.encode(np.zeros(1))
    decoded = codec.decode(document["calls"][1]["args"], document["shared"])
    assert decoded["table"].tobytes() == table.tobytes()
    assert codec.normalize(document) == codec.normalize({"format": codec.FORMAT, "calls": calls})
    # Nothing repeats: no table.
    single = {"format": codec.FORMAT, "calls": calls[:1]}
    assert codec.share(single) is single


def test_normalize_ignores_how_arrays_are_stored() -> None:
    zeros = np.zeros(1000)
    packed = {"calls": [{"result": codec.encode(zeros)}]}
    assert "zlib" in packed["calls"][0]["result"]["$nd"]
    raw = base64.b64encode(zeros.tobytes()).decode("ascii")
    plain = {"calls": [{"result": {"$nd": {"dtype": "<f8", "shape": [1000], "b64": raw}}}]}
    assert codec.normalize(packed) == plain
    assert codec.normalize(plain) == plain


def _scale(values: np.ndarray, factor: float, out: np.ndarray, offset: float = 1.0) -> float:
    """Write ``values * factor + offset`` into ``out`` and return the sum."""
    if factor == 0.0:
        raise ZeroDivisionError("division by zero")
    out[:] = values * factor + offset
    return float(out.sum())


def test_case_records_arguments_result_and_changes() -> None:
    case = Case("demo/scale", _scale, "A demo.")
    values = np.array([1.0, 2.0])
    out = np.zeros(2)
    assert case.call("doubles", values, 2.0, out) == 8.0
    document = case.document({"TZ": "UTC"})
    assert document["format"] == codec.FORMAT
    assert document["case"] == "demo/scale"
    assert document["function"] == "parity.test_codec:_scale"
    assert document["pinned"] == {"TZ": "UTC"}
    assert set(document["reference"]) == {"commit", "python", "libraries", "platform"}
    (call,) = document["calls"]
    assert list(call) == ["label", "args", "result", "after"]
    # Arguments by parameter name as they were before the call, defaults included.
    assert list(call["args"]) == ["values", "factor", "out", "offset"]
    assert codec.decode(call["args"]["out"]).tolist() == [0.0, 0.0]
    assert codec.decode(call["args"]["offset"]) == 1.0
    assert codec.decode(call["result"]) == 8.0
    # Only the argument the call changed is recorded again.
    assert list(call["after"]) == ["out"]
    assert codec.decode(call["after"]["out"]).tolist() == [3.0, 5.0]


def test_case_records_an_exception() -> None:
    case = Case("demo/scale", _scale, "A demo.")
    assert case.call("zero factor", np.array([1.0]), 0.0, np.zeros(1)) is None
    (call,) = case.document({})["calls"]
    assert call["raises"] == {"type": "ZeroDivisionError", "message": "division by zero"}
    assert "result" not in call and "after" not in call


def test_case_needs_calls_and_distinct_labels() -> None:
    case = Case("demo/scale", _scale, "A demo.")
    with pytest.raises(ValueError, match="no calls"):
        case.document({})
    case.call("a", np.array([1.0]), 1.0, np.zeros(1))
    with pytest.raises(ValueError, match="used twice"):
        case.call("a", np.array([1.0]), 1.0, np.zeros(1))


def test_a_compiled_function_is_named_by_its_source() -> None:
    from akkudoktoreos.devices.models import inverter

    assert function_name(inverter.ac_charge_factor) == (
        "akkudoktoreos.devices.models.inverter:ac_charge_factor"
    )
