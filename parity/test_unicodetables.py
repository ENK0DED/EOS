"""Tests of the Unicode tables generated for the Rust port."""

import pytest

from parity import unicodetables


def test_the_generated_file_is_the_one_of_this_python() -> None:
    assert unicodetables.main(["--check"]) == 0


def test_a_changed_file_is_reported(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(unicodetables, "render", lambda: "another text\n")
    assert unicodetables.main(["--check"]) == 1


def test_the_tables_hold_the_characters_of_the_review() -> None:
    decimals = unicodetables.decimal_runs()
    assert (0xFF10, 0xFF19, 0) in decimals  # full width digits: float("４１０") is 410.0
    assert 0xA0 in unicodetables.spaces()  # a no-break space is stripped
    escaped = unicodetables.not_printable_runs()
    assert any(first <= 0x200B <= last for first, last in escaped)  # zero width space
    assert not any(first <= 0xE9 <= last for first, last in escaped)


def test_the_lower_case_tables_hold_the_characters_of_the_review() -> None:
    runs = unicodetables.lower_runs()

    def lowered(code: int) -> int:
        for first, last, step, delta in runs:
            if first <= code <= last and (code - first) % step == 0:
                return code + delta
        return code

    # Capitals of Unicode 16, which Rust maps to lower case and Python 3.13 (Unicode 15.1)
    # leaves alone.
    assert lowered(0x1C89) == 0x1C89
    assert lowered(0xA7CB) == 0xA7CB
    assert lowered(ord("A")) == ord("a")
    assert lowered(0x0101) == 0x0101  # a lower case letter between capitals of a run
    assert (0x130, "i\u0307") in unicodetables.lower_specials()
    ignorable, cased = unicodetables.sigma_runs()
    assert any(first <= ord("'") <= last for first, last in ignorable)
    assert any(first <= ord("A") <= last for first, last in cased)
    assert not any(first <= ord("1") <= last for first, last in cased + ignorable)
