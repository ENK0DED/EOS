"""Record golden cases from the Python reference.

Usage, from the repository root with the environment outside the workspace::

    export UV_PROJECT_ENVIRONMENT="$HOME/.cache/eos-venv"
    uv run --frozen python -m parity.record --list
    uv run --frozen python -m parity.record <target> [<target> ...]   # or: all
    uv run --frozen python -m parity.record --check all

Recording writes ``parity/golden/<folder of the target>/**.json`` and removes case files
of the target that are no longer produced. ``--check`` writes nothing: it records again
and compares with the files, which shows that a recording repeats and that the files
belong to the reference.

The process pins what could change a result and starts itself again with these settings
(see ``PINNED``). Nothing below ``src/`` or ``tests/`` is written: no bytecode, and the
numba cache goes to ``NUMBA_CACHE_DIR`` (default ``~/.cache/eos-numba-parity``).
"""

import argparse
import importlib
import os
import sys
from pathlib import Path
from typing import Any, Optional

# Settings every recording runs with. They are written into each case.
PINNED = {
    # Local time of the process. Targets that use dates name their zone themselves.
    "TZ": "UTC",
    # Order of sets and of dicts built from them.
    "PYTHONHASHSEED": "0",
    # One thread for numba and for the linear algebra libraries behind numpy and scipy.
    "NUMBA_NUM_THREADS": "1",
    "OMP_NUM_THREADS": "1",
    "OPENBLAS_NUM_THREADS": "1",
    "MKL_NUM_THREADS": "1",
}

# Marks the process that runs with the pinned settings.
_PINNED_MARK = "EOS_PARITY_PINNED"

GOLDEN = Path(__file__).resolve().parent / "golden"


def _pinned_environment() -> dict[str, str]:
    """Return the environment of the recording process."""
    # numba settings change the compiled code (NUMBA_DISABLE_JIT, NUMBA_OPT, NUMBA_CPU_NAME...).
    environment = {
        name: value
        for name, value in os.environ.items()
        if not name.startswith("NUMBA_") or name == "NUMBA_CACHE_DIR"
    }
    environment.update(PINNED)
    environment.setdefault("NUMBA_CACHE_DIR", str(Path.home() / ".cache" / "eos-numba-parity"))
    environment["PYTHONDONTWRITEBYTECODE"] = "1"
    environment[_PINNED_MARK] = "1"
    return environment


def _first_difference(recorded: Any, stored: Any, path: str = "") -> Optional[str]:
    """Return the path of the first difference of two case contents, None if equal."""
    if isinstance(recorded, dict) and isinstance(stored, dict):
        for key in [*recorded, *(key for key in stored if key not in recorded)]:
            if key not in recorded or key not in stored:
                return f"{path}.{key} (only in one of them)"
            found = _first_difference(recorded[key], stored[key], f"{path}.{key}")
            if found:
                return found
        return None
    if isinstance(recorded, list) and isinstance(stored, list):
        if len(recorded) != len(stored):
            return f"{path} (length {len(recorded)} recorded, {len(stored)} stored)"
        for position, (left, right) in enumerate(zip(recorded, stored, strict=True)):
            found = _first_difference(left, right, f"{path}[{position}]")
            if found:
                return found
        return None
    return None if recorded == stored and type(recorded) is type(stored) else path or "."


def _record_target(name: str, check: bool) -> bool:
    """Record one target, or compare it with its files.

    Returns:
        False if ``check`` found a difference.
    """
    from parity import codec
    from parity.targets import TARGETS

    target = TARGETS[name]
    cases = importlib.import_module(target.module).record()
    folder = GOLDEN / target.folder
    texts: dict[Path, str] = {}
    for case in cases:
        if not case.name.startswith(target.folder + "/"):
            raise ValueError(f"case {case.name} is outside the folder of target {name}")
        path = GOLDEN / f"{case.name}.json"
        if path in texts:
            raise ValueError(f"target {name} records case {case.name} twice")
        texts[path] = codec.dumps(case.document(PINNED))
    stale = sorted(set(folder.rglob("*.json")) - set(texts)) if folder.is_dir() else []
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
        difference = _first_difference(
            codec.normalize(codec.loads(text)), codec.normalize(codec.loads(stored))
        )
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
    """
    arguments = sys.argv[1:] if arguments is None else arguments
    if os.environ.get(_PINNED_MARK) != "1":
        os.chdir(GOLDEN.parent.parent)  # the module is found from the repository root
        os.execve(  # noqa: S606 - starts this module again with the pinned settings
            sys.executable,
            [sys.executable, "-m", "parity.record", *arguments],
            _pinned_environment(),
        )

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
