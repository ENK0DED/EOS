"""Tests of the recording of a case: what is kept of a call that fails."""

import numpy as np

from akkudoktoreos.devices.models.jit import njit
from parity.case import TYPING_MESSAGE, Case


@njit
def first_of_row(table: np.ndarray, row: int) -> float:
    """Return ``table[row, 0]``: compiled code that indexes with two positions."""
    return table[row, 0]


def half(value: float) -> float:
    """Return half of a value, or raise for a negative one."""
    if value < 0.0:
        raise ValueError(f"{value} is negative")
    return value / 2.0


def test_an_exception_is_recorded_with_its_class_and_message() -> None:
    case = Case("demo/half", half, "A demo.")
    case.call("a value", 3.0)
    case.call("a negative value", -1.0)
    calls = case.document({})["calls"]
    assert "raises" not in calls[0]
    assert calls[1]["raises"] == {"type": "ValueError", "message": "-1.0 is negative"}


def test_a_typing_error_of_numba_is_recorded_without_its_text() -> None:
    case = Case("demo/first_of_row", first_of_row, "A demo.")
    case.call("two dimensions", np.ones((1, 1)), 0)
    case.call("one dimension", np.ones(1), 0)
    calls = case.document({})["calls"]
    assert "raises" not in calls[0]
    assert calls[1]["raises"] == {"type": "TypingError", "message": TYPING_MESSAGE}


def chained(value: float) -> float:
    """Raise ``ValueError`` from ``TypeError`` from ``KeyError``."""
    try:
        try:
            raise KeyError("inner")
        except KeyError as inner:
            raise TypeError("middle") from inner
    except TypeError as middle:
        raise ValueError(f"outer {value}") from middle


def without_cause(value: float) -> float:
    """Raise ``ValueError`` while handling ``KeyError``, ``from None``."""
    try:
        raise KeyError("inner")
    except KeyError:
        raise ValueError(f"outer {value}") from None


def in_handler(value: float) -> float:
    """Raise ``ValueError`` while handling ``KeyError``: a context, no cause."""
    try:
        raise KeyError("inner")
    except KeyError:
        raise ValueError(f"outer {value}")  # noqa: B904 - the implicit context is the test


def test_the_cause_chain_of_an_exception_is_recorded_in_a_case_that_asks() -> None:
    case = Case("demo/chained", chained, "A demo.", causes=True)
    case.call("a chain", 1.0)
    document = case.document({})
    assert document["causes"] is True
    assert document["calls"][0]["raises"] == {
        "type": "ValueError",
        "message": "outer 1.0",
        "cause": {
            "type": "TypeError",
            "message": "middle",
            "cause": {"type": "KeyError", "message": "'inner'"},
        },
    }


def test_a_case_that_does_not_ask_records_no_cause() -> None:
    case = Case("demo/chained", chained, "A demo.")
    case.call("a chain", 1.0)
    document = case.document({})
    assert "causes" not in document
    assert document["calls"][0]["raises"] == {"type": "ValueError", "message": "outer 1.0"}


def test_an_exception_without_cause_has_no_cause_entry() -> None:
    for function in (without_cause, in_handler):
        case = Case(f"demo/{function.__name__}", function, "A demo.", causes=True)
        case.call("no cause", 1.0)
        raises = case.document({})["calls"][0]["raises"]
        assert raises == {"type": "ValueError", "message": "outer 1.0"}
