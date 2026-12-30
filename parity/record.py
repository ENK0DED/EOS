"""Record golden cases from the Python reference.

Usage, from the repository root with the environment outside the workspace::

    export UV_PROJECT_ENVIRONMENT="$HOME/.cache/eos-venv-d7ec2cbe"
    uv run --frozen --no-sync python -m parity.record --list
    uv run --frozen --no-sync python -m parity.record <target> [<target> ...]   # or: all
    uv run --frozen --no-sync python -m parity.record --check all

Recording writes ``parity/golden/<folder of the target>/**.json`` and removes case files
of the target that are no longer produced. ``--check`` writes nothing: it records again
and compares with the files, which shows that a recording repeats and that the files
belong to the reference.

The process starts itself again with an environment that holds nothing but the pinned
settings (see ``PINNED`` and ``pinned_environment``), and then checks that these settings
are in effect. Nothing below ``src/`` or ``tests/`` is written: no bytecode, and the numba
cache goes to ``NUMBA_CACHE_DIR`` (default ``~/.cache/eos-numba-parity``).
"""

import argparse
import importlib
import io
import os
import re
import sys
import time
from collections.abc import Mapping
from pathlib import Path
from typing import Optional

# Settings every recording runs with. They are written into each case.
PINNED = {
    # Local time of the process. Targets that use dates name their zone themselves.
    "TZ": "UTC",
    # Language and number formats of the C library.
    "LC_ALL": "C.UTF-8",
    # Order of sets and of dicts built from them.
    "PYTHONHASHSEED": "0",
    # One thread for numba and for the linear algebra libraries behind numpy and scipy.
    "NUMBA_NUM_THREADS": "1",
    "OMP_NUM_THREADS": "1",
    "OPENBLAS_NUM_THREADS": "1",
    "MKL_NUM_THREADS": "1",
    # scikit-learn sets these two when it is imported (``sklearn/__init__.py``, settings of
    # Intel's OpenMP library). Pinned to its values, so that the environment is the same
    # before and after a target imported it.
    "KMP_DUPLICATE_LIB_OK": "True",
    "KMP_INIT_AT_FORK": "FALSE",
}

# Variables the recording process takes over from its caller: where the user's files and
# the programs (git) are. Everything else is dropped, because any variable can change a
# result: ``NPY_DISABLE_CPU_FEATURES`` and ``NUMBA_*`` the compiled code, ``PYTHONPATH``
# the sources, ``GLIBC_TUNABLES`` and ``LD_PRELOAD`` the math library, ``EOS_*`` the
# configuration.
KEPT = ("HOME", "PATH", "TMPDIR")

# numpy's settings a recording runs with (its defaults). The buffer size decides the
# order of every sum that converts or copies its input (``rust/PORTING.md``: chunks of
# 8192 values), the error handling whether an overflow or a division by zero is a warning
# or an exception.
NUMPY_BUFFER_SIZE = 8192
NUMPY_ERRORS = {"divide": "warn", "over": "warn", "under": "ignore", "invalid": "warn"}

# Where numba keeps compiled code. A path of the caller is kept: it changes no result.
_NUMBA_CACHE = "NUMBA_CACHE_DIR"

# Set in the process that was started with the pinned environment.
_PINNED_MARK = "EOS_PARITY_PINNED"

GOLDEN = Path(__file__).resolve().parent / "golden"

# Files above this size are written without the deep indentation: GitHub refuses a file
# of more than 100 MiB.
COMPACT_ABOVE_BYTES = 50_000_000


class NotPinnedError(RuntimeError):
    """The recording process does not run with the pinned settings."""


def pinned_environment(environment: Mapping[str, str]) -> dict[str, str]:
    """Return the environment of the recording process.

    Args:
        environment: The environment of the caller.

    Returns:
        The kept variables of the caller, the pinned settings, the numba cache folder and
        the settings that keep Python from writing bytecode next to the sources.
    """
    pinned = {name: environment[name] for name in KEPT if name in environment}
    pinned.update(PINNED)
    home = Path(environment.get("HOME", str(Path.home())))
    pinned[_NUMBA_CACHE] = environment.get(_NUMBA_CACHE) or str(
        home / ".cache" / "eos-numba-parity"
    )
    pinned["PYTHONDONTWRITEBYTECODE"] = "1"
    pinned[_PINNED_MARK] = "1"
    return pinned


def environment_problems(environment: Mapping[str, str]) -> list[str]:
    """Return how an environment differs from the pinned one, a line per variable."""
    expected = pinned_environment(environment)
    problems = [
        f"{name} is {environment.get(name)!r}, pinned is {value!r}"
        for name, value in expected.items()
        if environment.get(name) != value
    ]
    problems += [
        f"{name} is set, the pinned environment does not hold it"
        for name in sorted(set(environment) - set(expected))
    ]
    return problems


def process_problems() -> list[str]:
    """Return which pinned settings are not in effect in this process.

    The environment says what was asked for. This looks at what Python, numba and numpy
    made of it: a variable set after the start, or a setting changed by a target
    (``np.setbufsize``, ``np.seterr`` without restoring), shows here.
    """
    problems = environment_problems(os.environ)
    if time.timezone != 0 or time.daylight != 0:
        problems.append(f"the local time zone is {time.tzname}, pinned is UTC")
    if sys.flags.hash_randomization != 0:
        problems.append("str hashes are randomized")
    if sys.flags.optimize != 0:
        problems.append(f"Python runs with -O (level {sys.flags.optimize})")
    if not sys.flags.dont_write_bytecode or not sys.dont_write_bytecode:
        problems.append("Python writes bytecode files")
    from numba.core import config

    expected = {
        "DISABLE_JIT": 0,
        "NUMBA_NUM_THREADS": 1,
        "OPT": 3,
        "CPU_NAME": None,
        "CPU_FEATURES": None,
        "BOUNDSCHECK": None,
        "FASTMATH": None,
    }
    for name, value in expected.items():
        found = getattr(config, name, None)
        if found != value:
            problems.append(f"numba's {name} is {found!r}, the reference is {value!r}")
    import numpy as np

    if np.getbufsize() != NUMPY_BUFFER_SIZE:
        problems.append(
            f"numpy's buffer size is {np.getbufsize()}, the reference is {NUMPY_BUFFER_SIZE}"
        )
    if np.geterr() != NUMPY_ERRORS:
        problems.append(f"numpy's error handling is {np.geterr()}, the reference is {NUMPY_ERRORS}")
    return problems


def check_pinned() -> None:
    """Check that the pinned settings are in effect in this process.

    Raises:
        NotPinnedError: If they are not.
    """
    problems = process_problems()
    if problems:
        raise NotPinnedError(
            "The recording does not run with the pinned settings: " + "; ".join(problems) + "."
        )


def _file_text(text: str) -> str:
    """Return the text of a case as its file holds it: a large one with one line per call."""
    if len(text) <= COMPACT_ABOVE_BYTES:
        return text
    # A JSON string holds no line break, so only the layout changes.
    return re.sub(r"\n {3,}", "", text)


def _record_target(name: str, check: bool) -> bool:
    """Record one target, or compare it with its files.

    Returns:
        False if ``check`` found a difference.

    Raises:
        ValueError: If the target records no case, a case twice or a case outside its
            folder.
    """
    from parity import codec, reference
    from parity.targets import TARGETS

    target = TARGETS[name]
    # From here on a file that runs as a module is noted, also if sys.modules never holds it.
    reference.watch_executed()
    cases = importlib.import_module(target.module).record()
    # A target may have changed what was pinned, or loaded other sources.
    check_pinned()
    reference.check_loaded()
    if not cases:
        raise ValueError(f"target {name} records no case")
    folder = GOLDEN / target.folder
    texts: dict[Path, str] = {}
    for case in cases:
        if not case.name.startswith(target.folder + "/"):
            raise ValueError(f"case {case.name} is outside the folder of target {name}")
        path = GOLDEN / f"{case.name}.json"
        if path in texts:
            raise ValueError(f"target {name} records case {case.name} twice")
        texts[path] = _file_text(codec.dumps(case.document(PINNED)))
    # A target may have its folder inside this one, e.g. config/readiness in config.
    inner = [
        other for entry in TARGETS.values() if folder in (other := GOLDEN / entry.folder).parents
    ]
    stale = sorted(
        path
        for path in folder.rglob("*.json")
        if path not in texts and not any(other in path.parents for other in inner)
    )
    size = sum(len(text) for text in texts.values())

    if not check:
        for path, text in texts.items():
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="ascii", newline="\n")
        for path in stale:
            path.unlink()
            print(f"  removed {path.relative_to(GOLDEN)}")
        print(f"{name}: wrote {len(texts)} cases, {size} bytes")
        return True

    problems = [f"{path.relative_to(GOLDEN)}: not produced by the target" for path in stale]
    notes = []
    for path, text in texts.items():
        shown = path.relative_to(GOLDEN)
        if not path.is_file():
            problems.append(f"{shown}: missing")
            continue
        stored = path.read_text(encoding="ascii")
        if stored == text:
            continue
        try:
            stored_case = codec.normalize(codec.loads(stored))
        except ValueError as error:
            problems.append(f"{shown}: {error}")
            continue
        difference = codec.first_difference(codec.normalize(codec.loads(text)), stored_case)
        if difference:
            problems.append(f"{shown}: differs at {difference}")
        else:
            notes.append(f"{shown}: same content, other bytes (layout or zlib version)")
    for line in notes:
        print(f"  note: {line}")
    for line in problems:
        print(f"  FAILED: {line}")
    state = "differs from the files" if problems else "matches the files"
    print(f"{name}: {len(texts)} cases, {size} bytes, {state}")
    return not problems


def main(arguments: Optional[list[str]] = None) -> int:
    """Run the recorder.

    Args:
        arguments: Command line arguments, default ``sys.argv[1:]``.

    Returns:
        The exit code: 0 on success, 1 if ``--check`` found a difference.

    Raises:
        NotPinnedError: If the process does not run with the pinned settings although it
            was started as the pinned process.
    """
    arguments = sys.argv[1:] if arguments is None else arguments
    if os.environ.get(_PINNED_MARK) != "1":
        os.chdir(GOLDEN.parent.parent)  # the module is found from the repository root
        os.execve(  # noqa: S606 - starts this module again with the pinned settings
            sys.executable,
            # faulthandler: a crash of the reference writes the Python stack to stderr.
            [sys.executable, "-X", "faulthandler", "-m", "parity.record", *arguments],
            pinned_environment(os.environ),
        )
    # The mark alone proves nothing: it can be set from outside.
    check_pinned()
    # A line per target as it finishes, also into a file or a pipe.
    if isinstance(sys.stdout, io.TextIOWrapper):
        sys.stdout.reconfigure(line_buffering=True)

    from parity import reference
    from parity.targets import TARGETS

    parser = argparse.ArgumentParser(
        prog="python -m parity.record", description="Record golden cases from the reference."
    )
    parser.add_argument("targets", nargs="*", help="targets to record, or 'all'")
    parser.add_argument("--list", action="store_true", help="list the targets and exit")
    parser.add_argument(
        "--check", action="store_true", help="compare with the files instead of writing"
    )
    options = parser.parse_args(arguments)
    if options.list:
        for target in TARGETS.values():
            print(f"{target.name:18s} golden/{target.folder:18s} {target.summary}")
        return 0
    names = list(TARGETS) if options.targets == ["all"] else options.targets
    unknown = [name for name in names if name not in TARGETS]
    if unknown or not names:
        parser.error(f"unknown target {', '.join(unknown)}" if unknown else "no target given")

    reference.check()
    results = [_record_target(name, options.check) for name in names]
    return 0 if all(results) else 1


if __name__ == "__main__":
    sys.exit(main())
