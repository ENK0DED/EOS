"""Tests of the pinned settings of a recording and of the recording of a target."""

import json
import os
import subprocess  # noqa: S404 - runs the recorder with fixed arguments
import sys
from pathlib import Path
from types import ModuleType

import numpy as np
import pytest

from parity import record, reference
from parity.case import Case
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


def double(value: float) -> float:
    """Return twice a value."""
    return value * 2.0


def pair() -> np.ndarray:
    """Return an array of two elements."""
    return np.array([1.0, 2.0])


# A target that loads a helper without leaving it in sys.modules, recorded like
# ``python -m parity.record`` records a target of ``parity/targets``.
TRANSIENT_TARGET = """
import importlib.util
import sys
from pathlib import Path
from types import ModuleType

from parity import record, reference
from parity.case import Case
from parity.targets import TARGETS, Target

helper, golden = Path(sys.argv[1]), Path(sys.argv[2])


def double(value):
    return value * 2.0


def cases():
    spec = importlib.util.spec_from_file_location("transient", helper)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    case = Case("demo/double", double, "A demo.")
    case.call("one", module.value)
    return [case]


module = ModuleType("parity.targets.demo")
module.record = cases
sys.modules[module.__name__] = module
TARGETS["demo"] = Target("demo", "demo", module.__name__, "")
record.GOLDEN = golden
reference.check()
record.check_pinned()
try:
    record._record_target("demo", check=False)
except reference.NotTheReferenceError as error:
    print("refused:", error)
else:
    print("recorded")
"""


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


class TestPinnedEnvironment:
    """``pinned_environment`` and ``environment_problems``: the settings of a recording."""

    def test_the_pinned_environment_holds_nothing_else(self) -> None:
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

    def test_an_environment_that_is_not_the_pinned_one_shows(self) -> None:
        marked = {**CALLER, "EOS_PARITY_PINNED": "1"}
        problems = record.environment_problems(marked)
        assert "TZ is 'Europe/Berlin', pinned is 'UTC'" in problems
        assert "PYTHONHASHSEED is 'random', pinned is '0'" in problems
        assert "NUMBA_NUM_THREADS is None, pinned is '1'" in problems
        for name in ("NPY_DISABLE_CPU_FEATURES", "NUMBA_DISABLE_JIT", "PYTHONPATH", "LD_PRELOAD"):
            assert f"{name} is set, the pinned environment does not hold it" in problems


class TestProcessProblems:
    """``process_problems`` and ``check_pinned``: the settings as they are in effect."""

    def test_settings_changed_inside_the_process_show(
        self, monkeypatch: pytest.MonkeyPatch
    ) -> None:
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

    def test_changed_settings_of_numpy_show(self) -> None:
        # A target that changes them and does not restore them would record the results of
        # another numpy: converting sums add in chunks of the buffer size.
        import numpy as np

        assert np.getbufsize() == record.NUMPY_BUFFER_SIZE
        assert np.geterr() == record.NUMPY_ERRORS
        size = np.setbufsize(4096)
        try:
            assert "numpy's buffer size is 4096, the reference is 8192" in record.process_problems()
        finally:
            np.setbufsize(size)
        errors = np.seterr(over="ignore")
        try:
            problems = [p for p in record.process_problems() if "error handling" in p]
            assert len(problems) == 1 and "'over': 'ignore'" in problems[0]
        finally:
            np.seterr(**errors)
        assert not [p for p in record.process_problems() if "numpy's" in p]

    def test_disabled_instruction_sets_are_refused(self) -> None:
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


class TestRecorder:
    """The recorder as a program, and the recording of a target."""

    def test_the_recorder_pins_whatever_the_caller_set(self) -> None:
        # The caller's settings would change results: the restart drops them.
        caller = {**os.environ, "TZ": "Europe/Berlin", "NPY_DISABLE_CPU_FEATURES": "X86_V3"}
        caller["NUMBA_DISABLE_JIT"] = "1"
        outcome = _recorder(caller, "--check", "models_appliance")
        assert outcome.returncode == 0, outcome.stderr
        assert "matches the files" in outcome.stdout

    def test_the_mark_of_the_pinned_process_is_not_trusted(self) -> None:
        # The reported defect: with the mark set from outside, the recorder took the caller's
        # time zone and numba settings and still wrote the pinned ones into the cases.
        caller = {**os.environ, "EOS_PARITY_PINNED": "1", "NUMBA_DISABLE_JIT": "1"}
        caller["TZ"] = "Europe/Berlin"
        outcome = _recorder(caller, "--check", "models_appliance")
        assert outcome.returncode != 0
        assert "NotPinnedError" in outcome.stderr
        assert "TZ is 'Europe/Berlin', pinned is 'UTC'" in outcome.stderr
        assert "NUMBA_DISABLE_JIT is set" in outcome.stderr

    def test_a_helper_that_a_target_ran_without_keeping_it_is_refused(self, tmp_path: Path) -> None:
        # The check of the loaded modules has a test of its own. This one is for the
        # recorder: it must start the watch before the target runs, in a process where
        # nothing else started it.
        helper = tmp_path / "helper.py"
        helper.write_text("value = 16.0\n", encoding="ascii")
        golden = tmp_path / "golden"
        outcome = subprocess.run(  # noqa: S603 - fixed arguments, no shell
            [sys.executable, "-c", TRANSIENT_TARGET, str(helper), str(golden)],
            cwd=ROOT,
            env=record.pinned_environment(os.environ),
            capture_output=True,
            text=True,
            check=False,
        )
        assert outcome.returncode == 0, outcome.stderr
        assert outcome.stdout.startswith("refused: This is not the Python reference"), outcome
        assert f"sys.modules does not hold was loaded from {helper.resolve()}" in outcome.stdout
        assert not golden.exists()

    def test_a_target_without_cases_is_an_error(self, monkeypatch: pytest.MonkeyPatch) -> None:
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

    def test_a_file_with_a_key_twice_differs_from_the_recording(
        self,
        monkeypatch: pytest.MonkeyPatch,
        tmp_path: Path,
        capsys: pytest.CaptureFixture[str],
    ) -> None:
        # The reported defect: ``--check`` read such a file as "same content, other bytes".
        def cases() -> list[Case]:
            case = Case("demo/double", double, "A demo.")
            case.call("one", 1.0)
            return [case]

        module = ModuleType("parity.targets.demo")
        module.record = cases  # type: ignore[attr-defined]
        monkeypatch.setitem(sys.modules, "parity.targets.demo", module)
        monkeypatch.setitem(TARGETS, "demo", Target("demo", "demo", "parity.targets.demo", ""))
        monkeypatch.setattr(record, "check_pinned", lambda: None)
        monkeypatch.setattr(reference, "check_loaded", lambda: None)
        monkeypatch.setattr(record, "GOLDEN", tmp_path)
        assert record._record_target("demo", check=False)
        assert record._record_target("demo", check=True)
        file = tmp_path / "demo" / "double.json"
        text = file.read_text(encoding="ascii")
        key = ' "case": "demo/double",\n'
        assert text.count(key) == 1
        file.write_text(text.replace(key, ' "case": "demo/other",\n' + key), encoding="ascii")
        capsys.readouterr()
        assert not record._record_target("demo", check=True)
        assert "demo/double.json: the key 'case' occurs twice" in capsys.readouterr().out

    def test_a_file_with_an_unknown_entry_differs_from_the_recording(
        self,
        monkeypatch: pytest.MonkeyPatch,
        tmp_path: Path,
        capsys: pytest.CaptureFixture[str],
    ) -> None:
        # The reported defect: the normal form dropped an entry next to the tag of an array,
        # and ``--check`` read the file as "same content, other bytes". The Rust loader
        # refuses such a file.
        def cases() -> list[Case]:
            case = Case("demo/pair", pair, "A demo.")
            case.call("one")
            return [case]

        module = ModuleType("parity.targets.demo")
        module.record = cases  # type: ignore[attr-defined]
        monkeypatch.setitem(sys.modules, "parity.targets.demo", module)
        monkeypatch.setitem(TARGETS, "demo", Target("demo", "demo", "parity.targets.demo", ""))
        monkeypatch.setattr(record, "check_pinned", lambda: None)
        monkeypatch.setattr(reference, "check_loaded", lambda: None)
        monkeypatch.setattr(record, "GOLDEN", tmp_path)
        assert record._record_target("demo", check=False)
        file = tmp_path / "demo" / "pair.json"
        document = json.loads(file.read_text(encoding="ascii"))
        (call,) = document["calls"]
        assert set(call["result"]) == {"$nd"}
        # Other bytes alone are the same content: the check passes with a note.
        file.write_text(json.dumps(document), encoding="ascii")
        capsys.readouterr()
        assert record._record_target("demo", check=True)
        assert "demo/pair.json: same content, other bytes" in capsys.readouterr().out
        for place, where in ((call["result"], "next to"), (call["result"]["$nd"], "in")):
            place["other"] = 1
            file.write_text(json.dumps(document), encoding="ascii")
            assert not record._record_target("demo", check=True)
            message = f"demo/pair.json: calls[0].result: unexpected entry 'other' {where} '$nd'"
            assert message in capsys.readouterr().out
            del place["other"]
        # A chain of references is no other storage of the same content either: the Rust
        # loader refuses a reference inside the shared table.
        document["shared"] = {"s0": {"$shared": "s1"}, "s1": call["result"]}
        call["result"] = {"$shared": "s0"}
        file.write_text(json.dumps(document), encoding="ascii")
        assert not record._record_target("demo", check=True)
        message = "demo/pair.json: shared.s0: the shared value 's0' refers to the shared value 's1'"
        assert message in capsys.readouterr().out

    def test_every_target_names_a_module_with_a_record_function(self) -> None:
        import importlib

        for target in TARGETS.values():
            assert callable(importlib.import_module(target.module).record), target.name


def test_a_large_case_is_written_with_one_line_per_call(monkeypatch: pytest.MonkeyPatch) -> None:
    """GitHub refuses files above 100 MiB, so a large file goes without deep indentation."""
    text = '{\n "calls": [\n  {\n   "label": "a\\n    b",\n   "result": [\n    1,\n    2\n   ]\n  }\n ]\n}\n'
    assert record._file_text(text) == text
    monkeypatch.setattr(record, "COMPACT_ABOVE_BYTES", 10)
    compact = record._file_text(text)
    assert compact.splitlines()[2] == '  {"label": "a\\n    b","result": [1,2]'
    assert json.loads(compact) == json.loads(text)
