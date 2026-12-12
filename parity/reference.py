"""The Python reference that golden cases are recorded from.

Golden cases are only valid for one state of the Python sources and one set of library
versions. ``check`` refuses to record from anything else, ``describe`` writes that state
into every case.
"""

import importlib.metadata
import os
import platform
import shutil
import subprocess  # noqa: S404 - runs git with fixed arguments
from pathlib import Path
from typing import Any

# The commit whose Python sources are the reference (plan decision 2).
COMMIT = "4b3ac88911852e6dea6b5954b720609c171d1bb5"

# Python version (major.minor) of the reference.
PYTHON = "3.13"

# Library versions of the reference, as locked in ``uv.lock`` at ``COMMIT``.
LIBRARIES = {
    "numpy": "2.4.6",
    "numba": "0.68.1",
    "llvmlite": "0.50.0",
    "scipy": "1.17.1",
    "pydantic": "2.14.4",
}

# Paths that must equal ``COMMIT``: the sources, the tests targets build inputs with, the lock.
PINNED_PATHS = ("src", "tests", "uv.lock")

ROOT = Path(__file__).resolve().parent.parent


class NotTheReferenceError(RuntimeError):
    """The Python environment or the sources are not the reference."""


def _git(*arguments: str) -> subprocess.CompletedProcess[str]:
    """Run git in the repository."""
    git = shutil.which("git")
    if git is None:
        raise NotTheReferenceError(
            "git is needed to check the sources against the reference commit"
        )
    return subprocess.run(  # noqa: S603 - fixed arguments, no shell
        [git, "-C", str(ROOT), *arguments], capture_output=True, text=True, check=False
    )


def check() -> None:
    """Check that the sources and the libraries are the reference.

    Raises:
        NotTheReferenceError: If a pinned path differs from the reference commit (changed, staged
            or untracked files), or a library or Python has another version.
    """
    problems = []
    if not platform.python_version().startswith(PYTHON + "."):
        problems.append(f"Python is {platform.python_version()}, the reference is {PYTHON}")
    for name, expected in LIBRARIES.items():
        try:
            found = importlib.metadata.version(name)
        except importlib.metadata.PackageNotFoundError:
            found = "not installed"
        if found != expected:
            problems.append(f"{name} is {found}, the reference is {expected}")
    diff = _git("diff", "--quiet", COMMIT, "--", *PINNED_PATHS)
    if diff.returncode == 1:
        problems.append(f"{', '.join(PINNED_PATHS)} differ from the reference commit {COMMIT}")
    elif diff.returncode != 0:
        problems.append(f"git diff against {COMMIT} failed: {diff.stderr.strip()}")
    untracked = _git("status", "--porcelain", "--untracked-files=all", "--", *PINNED_PATHS)
    if untracked.returncode != 0:
        problems.append(f"git status failed: {untracked.stderr.strip()}")
    else:
        new = [line[3:] for line in untracked.stdout.splitlines() if line.startswith("??")]
        if new:
            problems.append(f"untracked files in the reference paths: {', '.join(new)}")
    if problems:
        raise NotTheReferenceError("This is not the Python reference: " + "; ".join(problems) + ".")


def describe() -> dict[str, Any]:
    """Return the reference description written into every case.

    The platform is part of it: the results of the math library (``exp``, ``sin``, ...)
    belong to the C library and processor they were computed with.
    """
    try:
        libc = os.confstr("CS_GNU_LIBC_VERSION") or ""
    except (ValueError, OSError):
        libc = " ".join(platform.libc_ver())
    return {
        "commit": COMMIT,
        "python": platform.python_version(),
        "libraries": {name: importlib.metadata.version(name) for name in LIBRARIES},
        "platform": {
            "system": platform.system(),
            "machine": platform.machine(),
            "libc": libc,
        },
    }
