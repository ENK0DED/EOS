"""Tests of the check that recordings come from the Python reference."""

import pytest

from parity import reference


def test_this_checkout_is_the_reference() -> None:
    reference.check()
    described = reference.describe()
    assert described["commit"] == reference.COMMIT
    assert described["libraries"] == reference.LIBRARIES
    assert described["python"].startswith(reference.PYTHON + ".")
    assert set(described["platform"]) == {"system", "machine", "libc"}


def test_another_library_version_is_refused(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setitem(reference.LIBRARIES, "numpy", "1.0.0")
    with pytest.raises(reference.NotTheReferenceError, match="numpy is .*, the reference is 1.0.0"):
        reference.check()


def test_a_missing_library_is_refused(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setitem(reference.LIBRARIES, "no-such-library", "1.0.0")
    with pytest.raises(reference.NotTheReferenceError, match="no-such-library is not installed"):
        reference.check()


def test_other_sources_are_refused(monkeypatch: pytest.MonkeyPatch) -> None:
    # The parent of the reference commit has other sources.
    monkeypatch.setattr(reference, "COMMIT", reference.COMMIT + "~1")
    with pytest.raises(reference.NotTheReferenceError, match="differ from the reference commit"):
        reference.check()


def test_another_python_is_refused(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(reference, "PYTHON", "2.7")
    with pytest.raises(reference.NotTheReferenceError, match="Python is .*, the reference is 2.7"):
        reference.check()
