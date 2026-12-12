"""Tests of the check that recordings come from the Python reference."""

import hashlib
import importlib
import importlib.metadata
import importlib.util
import os
import py_compile
import subprocess  # noqa: S404 - runs Python and git with fixed arguments
import sys
import zipfile
from collections.abc import Iterator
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


def _git(checkout: Path, *arguments: str) -> None:
    """Run git in a checkout."""
    subprocess.run(["git", "-C", str(checkout), *arguments], check=True)  # noqa: S603, S607


@pytest.fixture(scope="module")
def reference_clone(tmp_path_factory: pytest.TempPathFactory) -> Path:
    """A second checkout of the reference commit, as a worktree of another agent is one."""
    checkout = tmp_path_factory.mktemp("reference") / "checkout"
    source = str(reference.source_checkout())
    for command in (
        ["git", "clone", "--quiet", "--shared", "--no-checkout", source, str(checkout)],
        ["git", "-C", str(checkout), "checkout", "--quiet", "--detach", reference.COMMIT],
    ):
        subprocess.run(command, check=True)  # noqa: S603 - fixed arguments, no shell
    return checkout


@pytest.fixture
def checkout(reference_clone: Path) -> Iterator[Path]:
    """The second checkout, in the state of the reference commit before and after a test."""
    yield reference_clone
    _git(reference_clone, "reset", "--quiet", "--hard", reference.COMMIT)
    _git(reference_clone, "clean", "--quiet", "-fdx")


class TestCheck:
    """``check``: the sources, libraries and platform before a recording."""

    def test_the_imported_sources_are_the_reference(self) -> None:
        reference.check()
        reference.check_loaded()
        described = reference.describe()
        assert described["commit"] == reference.COMMIT
        assert described["python"].startswith(reference.PYTHON + ".")
        assert list(described["libraries"]) == list(reference.DESCRIBED)
        assert len(described["lock"]) == 64
        assert described["platform"] == {
            "system": reference.SYSTEM,
            "machine": reference.MACHINE,
            "libc": reference.LIBC,
            "simd": list(reference.SIMD),
        }

    @pytest.mark.parametrize("library", ["numpy", "pandas", "pvlib", "statsmodels", "fastapi"])
    def test_another_library_version_is_refused(
        self, monkeypatch: pytest.MonkeyPatch, library: str
    ) -> None:
        installed = reference._installed_version

        def other(name: str) -> str:
            return "0.0.1" if name == library else installed(name)

        monkeypatch.setattr(reference, "_installed_version", other)
        with pytest.raises(
            reference.NotTheReferenceError, match=f"{library} is 0.0.1, the reference"
        ):
            reference.check()

    def test_a_missing_library_is_refused(self, monkeypatch: pytest.MonkeyPatch) -> None:
        installed = reference._installed_version

        def missing(name: str) -> str:
            return installed("no-such-library") if name == "scipy" else installed(name)

        monkeypatch.setattr(reference, "_installed_version", missing)
        with pytest.raises(reference.NotTheReferenceError, match="scipy is not installed"):
            reference.check()

    def test_other_sources_are_refused(self, monkeypatch: pytest.MonkeyPatch) -> None:
        # The parent of the reference commit has other sources.
        importlib.import_module(reference.PACKAGE)
        monkeypatch.setattr(reference, "COMMIT", reference.COMMIT + "~1")
        with pytest.raises(
            reference.NotTheReferenceError, match="differ from the reference commit"
        ):
            reference.check()
        with pytest.raises(
            reference.NotTheReferenceError, match="differ from the reference commit"
        ):
            reference.check_loaded()

    def test_another_python_is_refused(self, monkeypatch: pytest.MonkeyPatch) -> None:
        monkeypatch.setattr(reference, "PYTHON", "2.7")
        with pytest.raises(
            reference.NotTheReferenceError, match="Python is .*, the reference is 2.7"
        ):
            reference.check()

    def test_other_instruction_sets_are_refused(self, monkeypatch: pytest.MonkeyPatch) -> None:
        monkeypatch.setattr(reference, "SIMD", ("X86_V2",))
        with pytest.raises(reference.NotTheReferenceError, match="numpy uses the instruction sets"):
            reference.check()

    @pytest.mark.parametrize(
        ("constant", "other", "message"),
        [
            ("SYSTEM", "Darwin", "the system is 'Linux', the reference is 'Darwin'"),
            ("MACHINE", "aarch64", "the machine is 'x86_64', the reference is 'aarch64'"),
            ("LIBC", "glibc 2.17", "the C library is 'glibc 2.43', the reference is 'glibc 2.17'"),
        ],
    )
    def test_another_platform_is_refused(
        self, monkeypatch: pytest.MonkeyPatch, constant: str, other: str, message: str
    ) -> None:
        # The reported defect: system, processor and C library were written into every
        # case and compared with nothing.
        assert reference.platform_problems() == []
        monkeypatch.setattr(reference, constant, other)
        assert reference.platform_problems() == [message]
        with pytest.raises(reference.NotTheReferenceError, match=message):
            reference.check()


class TestLockedVersions:
    """``locked_versions`` and ``lock_versions``: the libraries of ``uv.lock``."""

    def test_the_libraries_are_those_of_the_lock(self) -> None:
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

    def test_a_lock_without_the_project_is_refused(self) -> None:
        with pytest.raises(reference.NotTheReferenceError, match="does not hold the project"):
            reference.locked_versions('[[package]]\nname = "numpy"\nversion = "1"\n')

    def test_every_package_of_the_lock_has_its_versions(self) -> None:
        # Development tools and packages of other platforms included, the project not.
        assert reference.lock_versions(LOCK) == {
            "numpy": {"2.4.6"},
            "uvicorn": {"0.30.0"},
            "h11": {"0.14.0"},
            "uvloop": {"0.19.0"},
            "pywin32": {"306"},
            "pytest": {"8.3.3"},
        }


class TestSourceCheckout:
    """``source_checkout``: where Python imports the package from."""

    def test_the_sources_that_count_are_those_python_imports(self) -> None:
        # In a worktree the recorder is another checkout than the one the package comes from.
        root = reference.source_checkout()
        assert (root / "src" / reference.PACKAGE / "__init__.py").is_file()
        assert reference.checkout_problems(root) == []

    def test_a_package_from_another_folder_is_refused(self, tmp_path: Path) -> None:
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

    def test_a_package_from_another_git_checkout_is_refused(self, tmp_path: Path) -> None:
        # A checkout with the right layout that does not hold the reference commit.
        package = tmp_path / "src" / "akkudoktoreos"
        package.mkdir(parents=True)
        (package / "__init__.py").write_text("", encoding="ascii")
        subprocess.run(["git", "init", "--quiet", str(tmp_path)], check=True)  # noqa: S603, S607
        outcome = _check_in_new_process({"PYTHONPATH": str(tmp_path / "src")})
        assert outcome.returncode != 0
        assert "NotTheReferenceError" in outcome.stderr
        assert "git ls-tree" in outcome.stderr and "failed" in outcome.stderr


class TestCheckoutProblems:
    """``checkout_problems``: the files on disk against the reference commit."""

    def test_a_checkout_of_the_commit_has_no_problems(self, checkout: Path) -> None:
        assert reference.checkout_of(checkout / "src" / "akkudoktoreos") == checkout.resolve()
        assert reference.checkout_problems(checkout) == []
        assert len(reference.reference_tree(checkout)) > 400

    def test_changed_added_and_missing_files_are_refused(self, checkout: Path) -> None:
        extra = checkout / "src" / "akkudoktoreos" / "extra.py"
        extra.write_text("X = 1\n", encoding="ascii")
        (problem,) = reference.checkout_problems(checkout)
        assert "the reference commit does not hold" in problem and "extra.py" in problem
        # It stays a problem when it is added to the index: the file is on disk.
        _git(checkout, "add", "-A")
        (problem,) = reference.checkout_problems(checkout)
        assert "the reference commit does not hold" in problem and "extra.py" in problem
        extra.unlink()

        init = checkout / "src" / "akkudoktoreos" / "__init__.py"
        init.write_text(init.read_text(encoding="utf-8") + "\n# changed\n", encoding="utf-8")
        (problem,) = reference.checkout_problems(checkout)
        assert "differ from the reference commit" in problem
        assert "changed: src/akkudoktoreos/__init__.py" in problem
        _git(checkout, "add", "-A")
        (problem,) = reference.checkout_problems(checkout)
        assert "differ from the reference commit" in problem

        _git(checkout, "reset", "--quiet", "--hard")
        assert reference.checkout_problems(checkout) == []
        lock = checkout / "uv.lock"
        lock.write_text(lock.read_text(encoding="utf-8") + "\n", encoding="utf-8")
        (problem,) = reference.checkout_problems(checkout)
        assert "changed: uv.lock" in problem

        _git(checkout, "reset", "--quiet", "--hard")
        init.unlink()
        (problem,) = reference.checkout_problems(checkout)
        assert "missing: src/akkudoktoreos/__init__.py" in problem

    @pytest.mark.parametrize("flag", ["assume-unchanged", "skip-worktree"])
    def test_a_change_that_the_index_hides_is_refused(self, checkout: Path, flag: str) -> None:
        # The reported defect: ``git diff`` trusts the index. It does not read a file that
        # is marked as unchanged there, and so found a changed source equal to the commit.
        path = "src/akkudoktoreos/__init__.py"
        _git(checkout, "update-index", f"--{flag}", path)
        init = checkout / path
        init.write_text(init.read_text(encoding="utf-8") + "\n# changed\n", encoding="utf-8")
        diff = subprocess.run(  # noqa: S603 - fixed arguments, no shell
            ["git", "-C", str(checkout), "diff", "--quiet", reference.COMMIT, "--", path],  # noqa: S607
            check=False,
        )
        assert diff.returncode == 0
        (problem,) = reference.checkout_problems(checkout)
        assert f"changed: {path}" in problem
        _git(checkout, "update-index", f"--no-{flag}", path)

    def test_a_change_that_is_only_staged_does_not_count(self, checkout: Path) -> None:
        # Python reads the files on disk, and those are the reference.
        init = checkout / "src" / "akkudoktoreos" / "__init__.py"
        original = init.read_bytes()
        init.write_bytes(original + b"\n# changed\n")
        _git(checkout, "add", "-A")
        init.write_bytes(original)
        assert reference.checkout_problems(checkout) == []

    def test_files_that_git_ignores_are_left_out(self, checkout: Path) -> None:
        cache = checkout / "src" / "akkudoktoreos" / "__pycache__"
        cache.mkdir(exist_ok=True)
        (cache / "extra.cpython-313.pyc").write_bytes(b"")
        assert reference.checkout_problems(checkout) == []


def _digest(content: bytes) -> str:
    """Return the hash of a content as a ``RECORD`` writes it."""
    return "sha256=" + reference._digest_of(hashlib.sha256(content))


@pytest.fixture
def library_file(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> Path:
    """A source file that stands for an installed file of ``pytest`` with the right hash."""
    file = tmp_path / "installed.py"
    file.write_text("X = 1\n", encoding="ascii")
    files = dict(reference.recorded_files())
    version = next(entry.version for entry in files.values() if entry.library == "pytest")
    files[str(file)] = reference.Recorded("pytest", version, _digest(file.read_bytes()))
    monkeypatch.setattr(reference, "recorded_files", lambda: files)
    module = type(sys)("installed")
    module.__file__ = str(file)
    monkeypatch.setitem(sys.modules, "installed", module)
    return file


class TestCheckLoaded:
    """``check_loaded``: where the modules of a recording came from."""

    def test_a_module_of_the_package_from_elsewhere_is_refused(
        self, monkeypatch: pytest.MonkeyPatch, tmp_path: Path
    ) -> None:
        # The package is found in the reference, but a part of it came from another file.
        stray = tmp_path / "stray.py"
        stray.write_text("", encoding="ascii")
        module = type(sys)("akkudoktoreos.stray")
        module.__file__ = str(stray)
        monkeypatch.setitem(sys.modules, "akkudoktoreos.stray", module)
        with pytest.raises(reference.NotTheReferenceError, match="akkudoktoreos.stray was loaded"):
            reference.check_loaded()

    def test_a_module_that_belongs_to_nothing_is_refused(
        self, monkeypatch: pytest.MonkeyPatch, tmp_path: Path
    ) -> None:
        # The reported defect: only modules of the package and of tests were looked at.
        stray = tmp_path / "helper.py"
        stray.write_text("", encoding="ascii")
        module = type(sys)("helper")
        module.__file__ = str(stray)
        monkeypatch.setitem(sys.modules, "helper", module)
        with pytest.raises(
            reference.NotTheReferenceError,
            match="module helper was loaded from .*helper.py, which belongs to no library",
        ):
            reference.check_loaded()

    def test_a_module_that_was_run_without_being_kept_is_refused(
        self, monkeypatch: pytest.MonkeyPatch, tmp_path: Path
    ) -> None:
        # The reported defect: only the modules that sys.modules still holds were looked
        # at. A loader can run a file without entering it there.
        monkeypatch.setattr(reference, "_EXECUTED", set())
        reference.watch_executed()
        stray = tmp_path / "transient.py"
        stray.write_text("value = 32\n", encoding="ascii")
        spec = importlib.util.spec_from_file_location("transient", stray)
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        assert module.value == 32 and "transient" not in sys.modules
        with pytest.raises(
            reference.NotTheReferenceError,
            match="a module that sys.modules does not hold was loaded from .*transient.py, "
            "which belongs to no library",
        ):
            reference.check_loaded()

    def test_a_file_of_the_recorder_that_was_run_without_being_kept_is_accepted(
        self, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        monkeypatch.setattr(reference, "_EXECUTED", set())
        reference.watch_executed()
        spec = importlib.util.spec_from_file_location("transient", reference.__file__)
        assert spec is not None and spec.loader is not None
        spec.loader.exec_module(importlib.util.module_from_spec(spec))
        assert reference._EXECUTED == {str(Path(reference.__file__).resolve())}
        reference.check_loaded()

    def test_a_module_whose_file_is_gone_is_refused(
        self, monkeypatch: pytest.MonkeyPatch, tmp_path: Path
    ) -> None:
        # The reported defect: a file that was run and removed was skipped at the check,
        # like a generated name.
        monkeypatch.setattr(reference, "_EXECUTED", set())
        reference.watch_executed()
        stray = tmp_path / "gone.py"
        stray.write_text("value = 32\n", encoding="ascii")
        spec = importlib.util.spec_from_file_location("gone", stray)
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(module)
        stray.unlink()
        assert module.value == 32
        with pytest.raises(
            reference.NotTheReferenceError,
            match="a module that sys.modules does not hold was run from .*gone.py, which is "
            "no file now and cannot be checked",
        ):
            reference.check_loaded()

    def test_a_module_of_an_archive_that_was_not_kept_is_refused(
        self, monkeypatch: pytest.MonkeyPatch, tmp_path: Path
    ) -> None:
        # The reported defect: a module that zipimport ran passed once it was removed from
        # sys.modules, its origin inside the archive is no file.
        monkeypatch.setattr(reference, "_EXECUTED", set())
        reference.watch_executed()
        archive = tmp_path / "helpers.zip"
        with zipfile.ZipFile(archive, "w") as packed:
            packed.writestr("zip_helper.py", "value = 32\n")
        monkeypatch.syspath_prepend(str(archive))
        module = importlib.import_module("zip_helper")
        origin = "helpers.zip/zip_helper.py"
        try:
            assert module.value == 32
            with pytest.raises(
                reference.NotTheReferenceError,
                match=f"module zip_helper was loaded from .*{origin}, which belongs to no library",
            ):
                reference.check_loaded()
        finally:
            del sys.modules["zip_helper"]
        with pytest.raises(
            reference.NotTheReferenceError,
            match=f"was run from .*{origin}, which is no file now and cannot be checked",
        ):
            reference.check_loaded()

    def test_the_origin_of_a_module_is_resolved_when_it_runs(
        self, monkeypatch: pytest.MonkeyPatch, tmp_path: Path
    ) -> None:
        # A relative name is one file while the code runs and another, or none, later.
        monkeypatch.setattr(reference, "_EXECUTED", set())
        reference.watch_executed()
        (tmp_path / "there").mkdir()
        stray = tmp_path / "there" / "relative.py"
        stray.write_text("value = 32\n", encoding="ascii")
        monkeypatch.chdir(stray.parent)
        names: dict[str, int] = {}
        exec(compile(stray.read_text(encoding="ascii"), "relative.py", "exec"), names)  # noqa: S102
        monkeypatch.chdir(tmp_path)
        assert names["value"] == 32
        assert reference._EXECUTED == {str(stray.resolve())}
        with pytest.raises(
            reference.NotTheReferenceError,
            match="does not hold was loaded from .*there/relative.py, which belongs to no library",
        ):
            reference.check_loaded()

    def test_code_with_a_generated_name_is_not_taken_for_a_file(
        self, monkeypatch: pytest.MonkeyPatch, tmp_path: Path
    ) -> None:
        # numba and dataclasses compile text under names like these. Such code is not seen
        # (README, "Not checked"), and a file that happens to have the name is not blamed.
        monkeypatch.setattr(reference, "_EXECUTED", set())
        reference.watch_executed()
        monkeypatch.chdir(tmp_path)
        (tmp_path / "<string>").write_text("value = 1\n", encoding="ascii")
        for name in ("<string>", "<dynamic>", "<frozen made_up>"):
            exec(compile("value = 32\n", name, "exec"), {})  # noqa: S102
        assert reference._EXECUTED == set()
        reference.check_loaded()

    def test_a_file_of_a_library_with_its_hash_is_accepted(self, library_file: Path) -> None:
        assert library_file.is_file()
        reference.check_loaded()

    def test_a_library_that_the_lock_does_not_hold_is_refused(
        self, monkeypatch: pytest.MonkeyPatch
    ) -> None:
        # pytest is loaded here, and the lock holds it as a development tool.
        versions = reference.lock_versions

        def without_pytest(lock_text: str) -> dict[str, set[str]]:
            return {name: found for name, found in versions(lock_text).items() if name != "pytest"}

        monkeypatch.setattr(reference, "lock_versions", without_pytest)
        with pytest.raises(
            reference.NotTheReferenceError, match="pytest is .*, in the lock it is not held"
        ):
            reference.check_loaded()

    def test_a_changed_file_of_a_library_is_refused(self, library_file: Path) -> None:
        library_file.write_text("X = 2\n", encoding="ascii")
        with pytest.raises(
            reference.NotTheReferenceError,
            match="files of pytest .* are not those that were installed: .*installed.py",
        ):
            reference.check_loaded()

    def test_a_second_installation_in_another_version_is_refused(
        self, monkeypatch: pytest.MonkeyPatch, tmp_path: Path
    ) -> None:
        # The reported defect: the version of a library was that of the distribution that
        # was read last. A module from a second installation, in a version that the lock
        # does not hold and with the hashes of its own RECORD, passed as the locked one.
        file = tmp_path / "shadow.py"
        file.write_text("X = 1\n", encoding="ascii")
        shadow = reference.Recorded("pytest", "0.0.1", _digest(file.read_bytes()))
        files = {str(file): shadow, **reference.recorded_files()}
        monkeypatch.setattr(reference, "recorded_files", lambda: files)
        module = type(sys)("shadow")
        module.__file__ = str(file)
        monkeypatch.setitem(sys.modules, "shadow", module)
        lock = (reference.source_checkout() / "uv.lock").read_text(encoding="utf-8")
        (locked,) = reference.lock_versions(lock)["pytest"]
        with pytest.raises(
            reference.NotTheReferenceError, match=f"pytest is 0.0.1, in the lock it is {locked}"
        ) as raised:
            reference.check_loaded()
        # The installation in the locked version is loaded as well, and it is in order.
        assert f"pytest is {locked}" not in str(raised.value)
        assert "are not those that were installed" not in str(raised.value)

    def test_a_library_file_without_a_hash_is_refused(
        self, monkeypatch: pytest.MonkeyPatch, library_file: Path
    ) -> None:
        files = reference.recorded_files()
        files[str(library_file)] = files[str(library_file)]._replace(digest="")
        with pytest.raises(reference.NotTheReferenceError, match="pytest records no hash"):
            reference.check_loaded()

    def test_unchecked_bytecode_of_a_library_is_refused(self, library_file: Path) -> None:
        py_compile.compile(
            str(library_file), invalidation_mode=py_compile.PycInvalidationMode.UNCHECKED_HASH
        )
        with pytest.raises(
            reference.NotTheReferenceError,
            match="module installed runs from the bytecode file .*, which Python does not compare",
        ):
            reference.check_loaded()


class TestLibraryProblems:
    """``library_problems``: installed libraries against the lock and their ``RECORD``."""

    def test_the_files_of_numpy_are_those_that_were_installed(self) -> None:
        lock = (reference.source_checkout() / "uv.lock").read_text(encoding="utf-8")
        numpy = ("numpy", importlib.metadata.version("numpy"))
        assert reference.library_problems({numpy}, reference.lock_versions(lock)) == []
        # Extension modules are files like the others.
        compared = [path for path in reference._COMPARED if "/numpy/" in path]
        assert any(path.endswith(".so") for path in compared)
        assert all(reference._COMPARED[path][2] for path in compared)

    def test_another_version_than_that_of_the_lock_shows(self) -> None:
        (problem,) = reference.library_problems({("numpy", "2.0.0")}, {"numpy": {"0.0.1"}})
        assert problem == "numpy is 2.0.0, in the lock it is 0.0.1"

    def test_a_missing_file_shows(self, monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
        gone = str(tmp_path / "gone.py")
        files = {gone: reference.Recorded("gone", "1", _digest(b""))}
        monkeypatch.setattr(reference, "recorded_files", lambda: files)
        (problem,) = reference.library_problems({("gone", "1")}, {"gone": {"1"}})
        assert problem == f"files of gone 1 are not those that were installed: {gone}"

    def test_the_files_of_another_version_are_not_compared(
        self, monkeypatch: pytest.MonkeyPatch, tmp_path: Path
    ) -> None:
        # A distribution is judged by its own files, not by those of another installation.
        gone = str(tmp_path / "gone.py")
        files = {gone: reference.Recorded("gone", "2", _digest(b""))}
        monkeypatch.setattr(reference, "recorded_files", lambda: files)
        assert reference.library_problems({("gone", "1")}, {"gone": {"1"}}) == []


class TestUncheckedBytecode:
    """``unchecked_bytecode``: bytecode that Python runs without looking at the source."""

    @pytest.mark.parametrize(
        ("mode", "refused"),
        [
            (py_compile.PycInvalidationMode.UNCHECKED_HASH, True),
            (py_compile.PycInvalidationMode.CHECKED_HASH, False),
            (py_compile.PycInvalidationMode.TIMESTAMP, False),
        ],
    )
    def test_only_a_hash_based_file_that_is_not_compared_is_found(
        self, tmp_path: Path, mode: py_compile.PycInvalidationMode, refused: bool
    ) -> None:
        source = tmp_path / "module.py"
        source.write_text("X = 1\n", encoding="ascii")
        assert reference.unchecked_bytecode(source) is None
        cached = py_compile.compile(str(source), invalidation_mode=mode)
        assert cached is not None
        # What makes it dangerous: Python runs the old bytecode of a changed source.
        source.write_text("X = 2\n", encoding="ascii")
        assert reference.unchecked_bytecode(source) == (Path(cached) if refused else None)
