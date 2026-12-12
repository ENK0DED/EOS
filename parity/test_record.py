"""Tests of the pinned settings of a recording and of the recording of a target."""

import os
import subprocess  # noqa: S404 - runs the recorder with fixed arguments
import sys
from pathlib import Path
from types import ModuleType

import pytest

from parity import record, reference
from parity.targets import TARGETS, Target

ROOT = Path(__file__).resolve().parent.parent

CALLER = {
    "HOME": "/home/someone",
    "PATH": "/usr/bin",
    "TZ": "Europe/Berlin",
    "LANG": "de_DE.UTF-8",
    "PYTHONPATH": "/somewhere/else",
    "PYTHONHASHSEED": "random",
    "NPY_DISABLE_CPU_FEATURES": "X86_V3",
    "NUMBA_DISABLE_JIT": "1",
    "NUMBA_OPT": "0",
    "NUMBA_CACHE_DIR": "/var/cache/numba",
    "OMP_NUM_THREADS": "8",
    "GLIBC_TUNABLES": "glibc.cpu.hwcaps=-AVX2",
    "LD_PRELOAD": "/opt/other-libm.so",
    "EOS_DIR": "/somewhere",
}


def test_the_pinned_environment_holds_nothing_else() -> None:
    pinned = record.pinned_environment(CALLER)
    assert pinned == {
        "HOME": "/home/someone",
        "PATH": "/usr/bin",
        **record.PINNED,
        "NUMBA_CACHE_DIR": "/var/cache/numba",
        "PYTHONDONTWRITEBYTECODE": "1",
        "EOS_PARITY_PINNED": "1",
    }
    # It is a fixed point: the restarted process sees itself as pinned.
    assert record.pinned_environment(pinned) == pinned
    assert record.environment_problems(pinned) == []
    default = record.pinned_environment({"HOME": "/home/someone"})
    assert default["NUMBA_CACHE_DIR"] == "/home/someone/.cache/eos-numba-parity"


def test_an_environment_that_is_not_the_pinned_one_shows() -> None:
    marked = {**CALLER, "EOS_PARITY_PINNED": "1"}
    problems = record.environment_problems(marked)
    assert "TZ is 'Europe/Berlin', pinned is 'UTC'" in problems
    assert "PYTHONHASHSEED is 'random', pinned is '0'" in problems
    assert "NUMBA_NUM_THREADS is None, pinned is '1'" in problems
    for name in ("NPY_DISABLE_CPU_FEATURES", "NUMBA_DISABLE_JIT", "PYTHONPATH", "LD_PRELOAD"):
        assert f"{name} is set, the pinned environment does not hold it" in problems


def _recorder(environment: dict[str, str], *arguments: str) -> subprocess.CompletedProcess[str]:
    """Run the recorder in a new process."""
    return subprocess.run(  # noqa: S603 - fixed arguments, no shell
        [sys.executable, "-m", "parity.record", *arguments],
        cwd=ROOT,
        env=environment,
        capture_output=True,
        text=True,
        check=False,
    )


def test_the_recorder_pins_whatever_the_caller_set() -> None:
    # The caller's settings would change results: the restart drops them.
    caller = {**os.environ, "TZ": "Europe/Berlin", "NPY_DISABLE_CPU_FEATURES": "X86_V3"}
    caller["NUMBA_DISABLE_JIT"] = "1"
    outcome = _recorder(caller, "--check", "models_appliance")
    assert outcome.returncode == 0, outcome.stderr
    assert "matches the files" in outcome.stdout


def test_the_mark_of_the_pinned_process_is_not_trusted() -> None:
    # The reported defect: with the mark set from outside, the recorder took the caller's
    # time zone and numba settings and still wrote the pinned ones into the cases.
    caller = {**os.environ, "EOS_PARITY_PINNED": "1", "NUMBA_DISABLE_JIT": "1"}
    caller["TZ"] = "Europe/Berlin"
    outcome = _recorder(caller, "--check", "models_appliance")
    assert outcome.returncode != 0
    assert "NotPinnedError" in outcome.stderr
    assert "TZ is 'Europe/Berlin', pinned is 'UTC'" in outcome.stderr
    assert "NUMBA_DISABLE_JIT is set" in outcome.stderr


def test_settings_changed_inside_the_process_show(monkeypatch: pytest.MonkeyPatch) -> None:
    from numba.core import config

    for name, value in record.pinned_environment(os.environ).items():
        monkeypatch.setenv(name, value)
    for name in set(os.environ) - set(record.pinned_environment(os.environ)):
        monkeypatch.delenv(name)
    monkeypatch.setattr(sys, "dont_write_bytecode", True)
    monkeypatch.setattr(config, "NUMBA_NUM_THREADS", 1)
    # What is left are the interpreter flags of the test process, which was not started as
    # the pinned process.
    flags = ["str hashes are randomized", "Python writes bytecode files"]
    assert [p for p in record.process_problems() if p not in flags] == []
    monkeypatch.setattr(config, "DISABLE_JIT", 1)
    assert "numba's DISABLE_JIT is 1, the reference is 0" in record.process_problems()
    with pytest.raises(record.NotPinnedError, match="numba's DISABLE_JIT is 1"):
        record.check_pinned()


def test_disabled_instruction_sets_are_refused() -> None:
    # The recorder drops the variable; the check of the reference sees it if it is in effect.
    code = "from parity import reference; reference.check()"
    outcome = subprocess.run(  # noqa: S603 - fixed arguments, no shell
        [sys.executable, "-c", code],
        cwd=ROOT,
        env={**os.environ, "NPY_DISABLE_CPU_FEATURES": "X86_V3"},
        capture_output=True,
        text=True,
        check=False,
    )
    assert outcome.returncode != 0
    assert "numpy uses the instruction sets ['X86_V2']" in outcome.stderr


def test_a_target_without_cases_is_an_error(monkeypatch: pytest.MonkeyPatch) -> None:
    # The reported defect: such a target "matched the files" with 0 cases.
    module = ModuleType("parity.targets.nothing")
    module.record = lambda: []  # type: ignore[attr-defined]
    monkeypatch.setitem(sys.modules, "parity.targets.nothing", module)
    monkeypatch.setitem(
        TARGETS, "nothing", Target("nothing", "nothing", "parity.targets.nothing", "")
    )
    monkeypatch.setattr(record, "check_pinned", lambda: None)
    monkeypatch.setattr(reference, "check_loaded", lambda: None)
    with pytest.raises(ValueError, match="target nothing records no case"):
        record._record_target("nothing", check=True)


def test_every_target_names_a_module_with_a_record_function() -> None:
    import importlib

    for target in TARGETS.values():
        assert callable(importlib.import_module(target.module).record), target.name
