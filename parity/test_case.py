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
