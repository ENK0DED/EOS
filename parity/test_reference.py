"""Tests of the check that recordings come from the Python reference."""

import os
import subprocess  # noqa: S404 - runs Python and git with fixed arguments
import sys
from pathlib import Path

import pytest

from parity import reference

ROOT = Path(__file__).resolve().parent.parent

# A lock with a project, a dependency with an extra, one for another platform and a
# development tool.
LOCK = """
version = 1

[[package]]
name = "akkudoktor-eos"
source = { editable = "." }
dependencies = [
    { name = "numpy" },
    { name = "uvicorn", extra = ["standard"] },
    { name = "pywin32", marker = "sys_platform == 'win32'" },
]

[package.optional-dependencies]
dev = [{ name = "pytest" }]

[[package]]
name = "numpy"
version = "2.4.6"

[[package]]
name = "uvicorn"
version = "0.30.0"
dependencies = [{ name = "h11" }]

[package.optional-dependencies]
standard = [{ name = "uvloop", marker = "sys_platform != 'win32'" }]

[[package]]
name = "h11"
version = "0.14.0"

[[package]]
name = "uvloop"
version = "0.19.0"

[[package]]
name = "pywin32"
version = "306"

[[package]]
name = "pytest"
version = "8.3.3"
"""


def test_the_imported_sources_are_the_reference() -> None:
    reference.check()
    reference.check_loaded()
    described = reference.describe()
    assert described["commit"] == reference.COMMIT
    assert described["python"].startswith(reference.PYTHON + ".")
    assert list(described["libraries"]) == list(reference.DESCRIBED)
    assert len(described["lock"]) == 64
    assert set(described["platform"]) == {"system", "machine", "libc", "simd"}
    assert described["platform"]["simd"] == list(reference.SIMD)


def test_the_sources_that_count_are_those_python_imports() -> None:
    # In a worktree the recorder is another checkout than the one the package comes from.
    root = reference.source_checkout()
    assert (root / "src" / reference.PACKAGE / "__init__.py").is_file()
    assert reference.checkout_problems(root) == []


def test_the_libraries_are_those_of_the_lock() -> None:
    assert reference.locked_versions(LOCK) == {
        "h11": "0.14.0",
        "numpy": "2.4.6",
        "uvicorn": "0.30.0",
        "uvloop": "0.19.0",
    }
    lock = (reference.source_checkout() / "uv.lock").read_text(encoding="utf-8")
    locked = reference.locked_versions(lock)
    # Every library the review named, and no development tool.
    for name in ("numpy", "numba", "llvmlite", "scipy", "pandas", "pvlib", "scikit-learn"):
        assert name in locked
    for name in ("statsmodels", "pendulum", "fastapi", "pydantic", "pydantic-core"):
        assert name in locked
    assert "pytest" not in locked and "mypy" not in locked
    assert set(reference.DESCRIBED) <= set(locked)
    assert len(locked) > 50


def test_a_lock_without_the_project_is_refused() -> None:
    with pytest.raises(reference.NotTheReferenceError, match="does not hold the project"):
        reference.locked_versions('[[package]]\nname = "numpy"\nversion = "1"\n')


@pytest.mark.parametrize("library", ["numpy", "pandas", "pvlib", "statsmodels", "fastapi"])
def test_another_library_version_is_refused(monkeypatch: pytest.MonkeyPatch, library: str) -> None:
    installed = reference._installed_version

    def other(name: str) -> str:
        return "0.0.1" if name == library else installed(name)

    monkeypatch.setattr(reference, "_installed_version", other)
    with pytest.raises(reference.NotTheReferenceError, match=f"{library} is 0.0.1, the reference"):
        reference.check()


def test_a_missing_library_is_refused(monkeypatch: pytest.MonkeyPatch) -> None:
    installed = reference._installed_version

    def missing(name: str) -> str:
        return installed("no-such-library") if name == "scipy" else installed(name)

    monkeypatch.setattr(reference, "_installed_version", missing)
    with pytest.raises(reference.NotTheReferenceError, match="scipy is not installed"):
        reference.check()


def test_other_sources_are_refused(monkeypatch: pytest.MonkeyPatch) -> None:
    # The parent of the reference commit has other sources.
    monkeypatch.setattr(reference, "COMMIT", reference.COMMIT + "~1")
    with pytest.raises(reference.NotTheReferenceError, match="differ from the reference commit"):
        reference.check()
    with pytest.raises(reference.NotTheReferenceError, match="differ from the reference commit"):
        reference.check_loaded()


def test_another_python_is_refused(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(reference, "PYTHON", "2.7")
    with pytest.raises(reference.NotTheReferenceError, match="Python is .*, the reference is 2.7"):
        reference.check()


def test_other_instruction_sets_are_refused(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setattr(reference, "SIMD", ("X86_V2",))
    with pytest.raises(reference.NotTheReferenceError, match="numpy uses the instruction sets"):
        reference.check()


def _check_in_new_process(environment: dict[str, str]) -> subprocess.CompletedProcess[str]:
    """Run ``reference.check`` in a new Python process with more environment variables."""
    code = "from parity import reference; reference.check(); print('is the reference')"
    return subprocess.run(  # noqa: S603 - fixed arguments, no shell
        [sys.executable, "-c", code],
        cwd=ROOT,
        env={**os.environ, **environment},
        capture_output=True,
        text=True,
        check=False,
    )


def test_a_package_from_another_folder_is_refused(tmp_path: Path) -> None:
    # The reported defect: with another akkudoktoreos on PYTHONPATH the check passed,
    # because it looked at the checkout of the recorder only.
    assert "is the reference" in _check_in_new_process({}).stdout
    package = tmp_path / "akkudoktoreos"
    package.mkdir()
    (package / "__init__.py").write_text("", encoding="ascii")
    outcome = _check_in_new_process({"PYTHONPATH": str(tmp_path)})
    assert outcome.returncode != 0
    assert "NotTheReferenceError" in outcome.stderr
    assert f"is imported from {package}" in outcome.stderr


def test_a_package_from_another_git_checkout_is_refused(tmp_path: Path) -> None:
    # A checkout with the right layout that does not hold the reference commit.
    package = tmp_path / "src" / "akkudoktoreos"
    package.mkdir(parents=True)
    (package / "__init__.py").write_text("", encoding="ascii")
    subprocess.run(["git", "init", "--quiet", str(tmp_path)], check=True)  # noqa: S603, S607
    outcome = _check_in_new_process({"PYTHONPATH": str(tmp_path / "src")})
    assert outcome.returncode != 0
    assert "NotTheReferenceError" in outcome.stderr
    assert "git diff" in outcome.stderr and "failed" in outcome.stderr


def test_a_module_loaded_from_elsewhere_is_refused(
    monkeypatch: pytest.MonkeyPatch, tmp_path: Path
) -> None:
    # The package is found in the reference, but a part of it came from another file.
    stray = tmp_path / "stray.py"
    stray.write_text("", encoding="ascii")
    module = type(sys)("akkudoktoreos.stray")
    module.__file__ = str(stray)
    monkeypatch.setitem(sys.modules, "akkudoktoreos.stray", module)
    with pytest.raises(reference.NotTheReferenceError, match="akkudoktoreos.stray was loaded"):
        reference.check_loaded()


def test_changed_and_untracked_sources_are_refused(tmp_path: Path) -> None:
    # A second checkout of the reference commit, as a worktree of another agent is one.
    checkout = tmp_path / "checkout"
    source = str(reference.source_checkout())
    for command in (
        ["git", "clone", "--quiet", "--shared", "--no-checkout", source, str(checkout)],
        ["git", "-C", str(checkout), "checkout", "--quiet", "--detach", reference.COMMIT],
    ):
        subprocess.run(command, check=True)  # noqa: S603 - fixed arguments, no shell
    assert reference.checkout_of(checkout / "src" / "akkudoktoreos") == checkout.resolve()
    assert reference.checkout_problems(checkout) == []

    extra = checkout / "src" / "akkudoktoreos" / "extra.py"
    extra.write_text("X = 1\n", encoding="ascii")
    (problem,) = reference.checkout_problems(checkout)
    assert "untracked files" in problem and "extra.py" in problem
    extra.unlink()

    init = checkout / "src" / "akkudoktoreos" / "__init__.py"
    init.write_text(init.read_text(encoding="utf-8") + "\n# changed\n", encoding="utf-8")
    (problem,) = reference.checkout_problems(checkout)
    assert "differ from the reference commit" in problem
    subprocess.run(["git", "-C", str(checkout), "add", "-A"], check=True)  # noqa: S603, S607
    (problem,) = reference.checkout_problems(checkout)
    assert "differ from the reference commit" in problem

    lock = checkout / "uv.lock"
    subprocess.run(["git", "-C", str(checkout), "reset", "--quiet", "--hard"], check=True)  # noqa: S603, S607
    assert reference.checkout_problems(checkout) == []
    lock.write_text(lock.read_text(encoding="utf-8") + "\n", encoding="utf-8")
    assert len(reference.checkout_problems(checkout)) == 1
