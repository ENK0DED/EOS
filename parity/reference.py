"""The Python reference that golden cases are recorded from.

Golden cases are only valid for one state of the Python sources and one set of library
versions. ``check`` refuses to record from anything else, ``describe`` writes that state
into every case.

The sources that count are those Python imports, not those next to the recorder: several
checkouts (git worktrees) share one environment, in which ``akkudoktoreos`` is installed
from one of them. So ``check`` looks up where ``akkudoktoreos`` is imported from and
compares that checkout with the reference commit.
"""

import hashlib
import importlib.metadata
import importlib.util
import os
import platform
import shutil
import subprocess  # noqa: S404 - runs git with fixed arguments
import sys
import tomllib
from pathlib import Path
from typing import Any, Optional

# The commit whose Python sources are the reference (plan decision 2).
COMMIT = "4b3ac88911852e6dea6b5954b720609c171d1bb5"

# Python version (major.minor) of the reference.
PYTHON = "3.13"

# The package of the reference and the project of ``uv.lock`` that holds it.
PACKAGE = "akkudoktoreos"
PROJECT = "akkudoktor-eos"

# Paths of a checkout that must equal ``COMMIT``: the sources, the tests targets build
# inputs with, the lock. Modules that are imported from the first two are checked.
PINNED_PATHS = ("src", "tests", "uv.lock")
PINNED_MODULES = {PACKAGE: "src", "tests": "."}

# The libraries whose versions are written into every case, for the reader. ``check``
# compares all libraries the reference runs with (see ``locked_versions``), and the hash of
# the lock in every case stands for all of them.
DESCRIBED = (
    "numpy",
    "numba",
    "llvmlite",
    "scipy",
    "pandas",
    "scikit-learn",
    "statsmodels",
    "pvlib",
    "pendulum",
    "pydantic",
    "pydantic-core",
    "fastapi",
)

# The instruction sets numpy uses on the machine of the reference (x86-64 with AVX2): its
# baseline and the dispatched targets the processor supports. Reductions such as ``np.max``
# give other bits with other targets (the number of lanes of the vector code).
SIMD = ("X86_V2", "X86_V3")


class NotTheReferenceError(RuntimeError):
    """The Python environment or the sources are not the reference."""


def _git(folder: Path, *arguments: str) -> subprocess.CompletedProcess[str]:
    """Run git in a folder."""
    git = shutil.which("git")
    if git is None:
        raise NotTheReferenceError(
            "git is needed to check the sources against the reference commit"
        )
    return subprocess.run(  # noqa: S603 - fixed arguments, no shell
        [git, "-C", str(folder), *arguments], capture_output=True, text=True, check=False
    )


def checkout_of(path: Path) -> Optional[Path]:
    """Return the root of the git checkout that holds a path, None if there is none."""
    folder = path if path.is_dir() else path.parent
    found = _git(folder, "rev-parse", "--show-toplevel")
    if found.returncode != 0 or not found.stdout.strip():
        return None
    return Path(found.stdout.strip()).resolve()


def checkout_problems(root: Path) -> list[str]:
    """Return how the pinned paths of a checkout differ from the reference commit.

    Args:
        root: The root of a git checkout.

    Returns:
        A line per problem: changed or staged files, untracked files, or git failing (e.g.
        because the checkout does not hold the reference commit). Empty if the pinned
        paths equal the reference commit.
    """
    problems = []
    paths = ", ".join(PINNED_PATHS)
    diff = _git(root, "diff", "--quiet", COMMIT, "--", *PINNED_PATHS)
    if diff.returncode == 1:
        problems.append(f"{paths} of {root} differ from the reference commit {COMMIT}")
    elif diff.returncode != 0:
        problems.append(f"git diff of {root} against {COMMIT} failed: {diff.stderr.strip()}")
    untracked = _git(root, "status", "--porcelain", "--untracked-files=all", "--", *PINNED_PATHS)
    if untracked.returncode != 0:
        problems.append(f"git status of {root} failed: {untracked.stderr.strip()}")
    else:
        new = [line[3:] for line in untracked.stdout.splitlines() if line.startswith("??")]
        if new:
            problems.append(f"untracked files in the reference paths of {root}: {', '.join(new)}")
    return problems


def source_checkout() -> Path:
    """Return the root of the checkout that ``akkudoktoreos`` is imported from.

    Raises:
        NotTheReferenceError: If the package cannot be imported, or is not imported from
            ``src/akkudoktoreos`` of a git checkout (e.g. from an installed copy or from a
            folder on ``PYTHONPATH``).
    """
    try:
        spec = importlib.util.find_spec(PACKAGE)
    except (ImportError, ValueError) as error:
        raise NotTheReferenceError(f"{PACKAGE} cannot be imported: {error}") from error
    if spec is None or spec.origin is None:
        raise NotTheReferenceError(f"{PACKAGE} cannot be imported")
    package = Path(spec.origin).resolve().parent
    root = checkout_of(package)
    if root is None or package != root / "src" / PACKAGE:
        raise NotTheReferenceError(
            f"This is not the Python reference: {PACKAGE} is imported from {package}, which "
            f"is not src/{PACKAGE} of a git checkout."
        )
    return root


def _requirement_applies(requirement: dict[str, Any]) -> bool:
    """Return whether a dependency of the lock applies to this Python and platform."""
    marker = requirement.get("marker")
    if marker is None:
        return True
    from packaging.markers import Marker

    return bool(Marker(marker).evaluate({"extra": ""}))


def locked_versions(lock_text: str) -> dict[str, str]:
    """Return the versions of all libraries the reference runs with, from ``uv.lock``.

    These are the dependencies of the project and theirs, with the extras they ask for and
    without those that do not apply to this Python and platform. Development tools (the
    ``dev`` extra of the project) are not part of it.

    Args:
        lock_text: The content of ``uv.lock``.

    Returns:
        The version of each library by its name in the lock.

    Raises:
        NotTheReferenceError: If the lock does not hold the project or one of its
            dependencies.
    """
    packages = {package["name"]: package for package in tomllib.loads(lock_text)["package"]}
    if PROJECT not in packages:
        raise NotTheReferenceError(f"uv.lock does not hold the project {PROJECT}")
    versions: dict[str, str] = {}
    seen: set[tuple[str, str]] = set()
    pending = [(PROJECT, "")]
    while pending:
        name, extra = pending.pop()
        if (name, extra) in seen:
            continue
        seen.add((name, extra))
        if name not in packages:
            raise NotTheReferenceError(f"uv.lock does not hold the dependency {name}")
        package = packages[name]
        if name != PROJECT:
            versions[name] = package["version"]
        requirements = (
            package.get("optional-dependencies", {}).get(extra, [])
            if extra
            else package.get("dependencies", [])
        )
        for requirement in requirements:
            if _requirement_applies(requirement):
                pending.append((requirement["name"], ""))
                pending.extend((requirement["name"], more) for more in requirement.get("extra", []))
    return dict(sorted(versions.items()))


def _installed_version(name: str) -> str:
    """Return the installed version of a library, or that it is not installed."""
    try:
        return importlib.metadata.version(name)
    except importlib.metadata.PackageNotFoundError:
        return "not installed"


def simd() -> list[str]:
    """Return the instruction sets numpy uses in this process.

    These are numpy's baseline and those of its dispatched targets that the processor
    supports and that are not disabled (``NPY_DISABLE_CPU_FEATURES``).
    """
    # numpy has no public name for the module that knows its instruction sets.
    core = importlib.import_module("numpy._core._multiarray_umath")
    names = [*core.__cpu_baseline__, *core.__cpu_dispatch__]
    return [name for name in names if core.__cpu_features__.get(name)]


def check() -> None:
    """Check that the imported sources and the libraries are the reference.

    Raises:
        NotTheReferenceError: If ``akkudoktoreos`` is not imported from a checkout whose
            pinned paths equal the reference commit (changed, staged or untracked files), if
            a library of the lock or Python has another version, or if numpy uses other
            instruction sets.
    """
    problems = []
    if not platform.python_version().startswith(PYTHON + "."):
        problems.append(f"Python is {platform.python_version()}, the reference is {PYTHON}")
    root = source_checkout()
    problems += checkout_problems(root)
    if not problems:
        # The lock is that of the reference commit now.
        lock = (root / "uv.lock").read_text(encoding="utf-8")
        for name, expected in locked_versions(lock).items():
            found = _installed_version(name)
            if found != expected:
                problems.append(f"{name} is {found}, the reference is {expected}")
    if simd() != list(SIMD):
        problems.append(f"numpy uses the instruction sets {simd()}, the reference is {list(SIMD)}")
    if problems:
        raise NotTheReferenceError("This is not the Python reference: " + "; ".join(problems) + ".")


def check_loaded() -> None:
    """Check that the reference modules a recording used came from the reference.

    ``check`` looks at where ``akkudoktoreos`` is found before the targets run. A target
    could still import a part of it, or of ``tests``, from elsewhere (a changed
    ``sys.path``, a checkout with other tests). This looks at the modules that were loaded.

    Raises:
        NotTheReferenceError: If a loaded module of ``akkudoktoreos`` or ``tests`` is not a
            file of a checkout whose pinned paths equal the reference commit.
    """
    checked: dict[Path, list[str]] = {}
    problems = []
    for name, module in sorted(sys.modules.items()):
        top = name.partition(".")[0]
        if top not in PINNED_MODULES:
            continue
        origin = getattr(module, "__file__", None)
        if origin is None:
            origins = list(getattr(module, "__path__", []))  # a namespace package
            if not origins:
                continue
            origin = origins[0]
        file = Path(origin).resolve()
        root = checkout_of(file)
        expected = None if root is None else (root / PINNED_MODULES[top] / top).resolve()
        if root is None or expected is None or not file.is_relative_to(expected):
            problems.append(f"module {name} was loaded from {file}")
            continue
        if root not in checked:
            checked[root] = checkout_problems(root)
            problems += checked[root]
    if problems:
        raise NotTheReferenceError("This is not the Python reference: " + "; ".join(problems) + ".")


def describe() -> dict[str, Any]:
    """Return the reference description written into every case.

    The platform is part of it: the results of the math library (``exp``, ``sin``, ...)
    belong to the C library and processor they were computed with, and those of numpy's
    vector code to the instruction sets numpy uses (``simd``).
    """
    try:
        libc = os.confstr("CS_GNU_LIBC_VERSION") or ""
    except (ValueError, OSError):
        libc = " ".join(platform.libc_ver())
    lock = (source_checkout() / "uv.lock").read_bytes()
    return {
        "commit": COMMIT,
        "python": platform.python_version(),
        "lock": hashlib.sha256(lock).hexdigest(),
        "libraries": {name: _installed_version(name) for name in DESCRIBED},
        "platform": {
            "system": platform.system(),
            "machine": platform.machine(),
            "libc": libc,
            "simd": simd(),
        },
    }
