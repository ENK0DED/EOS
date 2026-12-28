"""Record the REST golden cases from the Python server.

Usage, from the repository root with the environment outside the workspace::

    export UV_PROJECT_ENVIRONMENT="$HOME/.cache/eos-venv-d7ec2cbe"
    uv run --frozen --no-sync python -m parity.rest.record --list
    uv run --frozen --no-sync python -m parity.rest.record all          # or case names, groups
    uv run --frozen --no-sync python -m parity.rest.record --check all  # record again, compare

Recording writes ``parity/rest/golden/<group>/<name>.json`` and removes case files that no
scenario produces any more (only with ``all``). ``--check`` writes nothing: it records
again and compares the bytes with the files (``--keep DIR`` writes the cases that differ
there). ``--out DIR`` writes into another folder.

The process starts itself again with the pinned environment of ``parity.record`` and
checks the reference (``parity.reference.check``). Every case is then recorded in a fresh
child process of its own, which serves one fresh server through its ASGI app: the server
keeps its state in singletons of the process. The child checks after the case that every
module it loaded belongs to the reference (``parity.reference.check_loaded``).
"""

from __future__ import annotations

import argparse
import concurrent.futures
import json
import os
import subprocess  # noqa: S404 - runs this module with fixed arguments
import sys
import tempfile
from pathlib import Path
from typing import Optional

from parity import record as golden_record
from parity.rest import format as fmt

_MODULE = "parity.rest.record"


def _selected(names: list[str]) -> list[str]:
    from parity.rest.cases import scenarios

    known = [scenario.name for scenario in scenarios()]
    if names == ["all"]:
        return known
    chosen = []
    for name in names:
        matches = [case for case in known if case == name or case.startswith(name + "/")]
        if not matches:
            raise SystemExit(f"unknown case or group {name!r}")
        chosen += [case for case in matches if case not in chosen]
    return chosen


def _child(name: str, out: Path) -> int:
    """Record one case in this process and write its document to ``out``."""
    from parity import reference
    from parity.rest import scenario as scenario_module
    from parity.rest.cases import scenarios

    golden_record.check_pinned()
    # The reference reads its command line into the configuration: it sees none.
    sys.argv = sys.argv[:1]
    reference.watch_executed()
    chosen = next(scenario for scenario in scenarios() if scenario.name == name)
    with tempfile.TemporaryDirectory(prefix="eos-rest-") as folder:
        # The resolved path: the server resolves its folders, a symlink in TMPDIR included.
        document = scenario_module.run(chosen, Path(folder).resolve() / "root")
    reference.check_loaded()
    document = {
        "format": document["format"],
        "case": document["case"],
        "description": document["description"],
        "reference": reference.describe(),
        "pinned": golden_record.PINNED,
        "setup": document["setup"],
        "startup": document["startup"],
        "exchanges": document["exchanges"],
        "shutdown": document["shutdown"],
    }
    out.write_text(fmt.dumps(document), encoding="ascii")
    return 0


def _record_one(name: str, folder: Path) -> tuple[str, Optional[str], str]:
    """Record a case in a child process; return its name, text (or None) and its log."""
    out = folder / (name.replace("/", "__") + ".json")
    completed = subprocess.run(  # noqa: S603 - this module with fixed arguments
        [sys.executable, "-m", _MODULE, "--child", name, "--child-out", str(out)],
        capture_output=True,
        text=True,
        check=False,
    )
    if completed.returncode != 0 or not out.is_file():
        return name, None, completed.stdout + completed.stderr
    return name, out.read_text(encoding="ascii"), ""


def _first_difference(stored: str, recorded: str) -> str:
    """Where two case texts differ first, for the report."""
    old, new = json.loads(stored), json.loads(recorded)
    for key in new:
        if old.get(key) == new[key]:
            continue
        if key == "exchanges" and isinstance(old.get(key), list):
            for index, exchange in enumerate(new[key]):
                previous = old[key][index] if index < len(old[key]) else None
                if previous != exchange:
                    parts = [
                        part
                        for part in exchange
                        if previous is None or previous.get(part) != exchange[part]
                    ]
                    return f"exchange {index} ({exchange['label']!r}): {', '.join(parts)}"
        return f"key {key!r}"
    return "the layout only"


def main(arguments: Optional[list[str]] = None) -> int:
    """Run the recorder; returns the exit code (1 if a check found a difference)."""
    arguments = sys.argv[1:] if arguments is None else arguments
    if os.environ.get(golden_record._PINNED_MARK) != "1":
        os.chdir(fmt.GOLDEN.parents[2])  # the repository root
        os.execve(  # noqa: S606 - starts this module again with the pinned settings
            sys.executable,
            [sys.executable, "-m", _MODULE, *arguments],
            golden_record.pinned_environment(os.environ),
        )
    parser = argparse.ArgumentParser(prog=f"python -m {_MODULE}", description=__doc__)
    parser.add_argument("cases", nargs="*", help="case names or groups (a ... f), or 'all'")
    parser.add_argument("--list", action="store_true", help="list the cases and exit")
    parser.add_argument("--check", action="store_true", help="compare with the files")
    parser.add_argument("--out", type=Path, help="write into this folder instead")
    parser.add_argument("--keep", type=Path, help="with --check: write differing cases here")
    parser.add_argument("--jobs", type=int, default=4, help="cases recorded at once")
    parser.add_argument("--child", help=argparse.SUPPRESS)
    parser.add_argument("--child-out", type=Path, help=argparse.SUPPRESS)
    options = parser.parse_args(arguments)
    if options.child:
        return _child(options.child, options.child_out)
    golden_record.check_pinned()
    if options.list:
        from parity.rest.cases import scenarios

        for scenario in scenarios():
            print(f"{scenario.name:40s} {len(scenario.steps):3d} steps")
        return 0
    if not options.cases:
        parser.error("no case given")
    from parity import reference

    reference.check()
    names = _selected(options.cases)
    folder = options.out or fmt.GOLDEN
    failed = False
    texts: dict[str, str] = {}
    with tempfile.TemporaryDirectory(prefix="eos-rest-record-") as scratch:
        with concurrent.futures.ThreadPoolExecutor(max_workers=max(1, options.jobs)) as pool:
            for name, text, log in pool.map(lambda n: _record_one(n, Path(scratch)), names):
                if text is None:
                    failed = True
                    print(f"  FAILED: {name}: the recording failed\n{log}")
                else:
                    texts[name] = text
    if failed:
        # Nothing is written or removed: a failed recording keeps every case file as it is.
        print(f"rest: {len(names) - len(texts)} of {len(names)} recordings failed, no file changed")
        return 1
    stale = []
    if options.cases == ["all"] and folder.is_dir():
        stale = sorted(set(fmt.case_names(folder)) - set(names))
    exchanges = sum(len(json.loads(text)["exchanges"]) for text in texts.values())
    if not options.check:
        for name, text in texts.items():
            path = fmt.case_path(name, folder)
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(text, encoding="ascii", newline="\n")
        for name in stale:
            fmt.case_path(name, folder).unlink()
            print(f"  removed {name}")
        print(f"rest: wrote {len(texts)} cases, {exchanges} exchanges")
        return 0
    for name in stale:
        failed = True
        print(f"  FAILED: {name}: not produced by a scenario")
    for name, text in texts.items():
        path = fmt.case_path(name, folder)
        if not path.is_file():
            failed = True
            print(f"  FAILED: {name}: missing")
            continue
        stored = path.read_text(encoding="ascii")
        if stored != text:
            failed = True
            print(f"  FAILED: {name}: differs at {_first_difference(stored, text)}")
            if options.keep:
                kept = fmt.case_path(name, options.keep)
                kept.parent.mkdir(parents=True, exist_ok=True)
                kept.write_text(text, encoding="ascii", newline="\n")
    state = "differs from the files" if failed else "matches the files"
    print(f"rest: {len(texts)} cases, {exchanges} exchanges, {state}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
