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
