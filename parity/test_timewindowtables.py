"""Tests of the Babel tables generated for the Rust crate eos-timewindow."""

import importlib.util
import sys
from pathlib import Path
from types import ModuleType

import pytest

GENERATE = Path(__file__).resolve().parent.parent / "rust/crates/eos-timewindow/tools/generate.py"


def _generate() -> ModuleType:
    """Load ``tools/generate.py`` of the crate as a module."""
    spec = importlib.util.spec_from_file_location("eos_timewindow_generate", GENERATE)
    if spec is None or spec.loader is None:
        raise ImportError(f"cannot load {GENERATE}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def test_the_generated_file_is_the_one_of_the_installed_babel(
    monkeypatch: pytest.MonkeyPatch, capsys: pytest.CaptureFixture[str]
) -> None:
    module = _generate()
    monkeypatch.setattr(sys, "argv", [str(GENERATE), "--check"])
    module.main()
    assert "all generated files match" in capsys.readouterr().out


def test_a_changed_file_is_reported(monkeypatch: pytest.MonkeyPatch) -> None:
    module = _generate()
    monkeypatch.setattr(module, "tables", lambda: "another text\n")
    monkeypatch.setattr(sys, "argv", [str(GENERATE), "--check"])
    with pytest.raises(SystemExit) as exit_info:
        module.main()
    assert exit_info.value.code == 1
