"""Golden cases of ``akkudoktoreos.core.version``.

The functions of the module read a file tree, the environment, package metadata and the
output of ``git``. The wrappers here build a small tree in a fresh temporary folder from a
descriptor (a list of entries, see ``_build``), change into it and pass paths relative to
it, so that no name of a folder above the tree reaches a pattern. Paths in results and
messages are given relative to the folder: the resolved folder itself is ``<tmp>``.

``git`` is a shell script in the tree (``_FAKE_GIT``) that writes its arguments to a file
and answers from files of the descriptor; the wrappers put its folder on ``PATH``, so the
reference runs it through ``subprocess.run`` as it runs the real ``git``. The module
constants that name the package (``DIR_PACKAGE_ROOT``, ``VERSION_DATE_FILE``,
``EXCLUDED_FILES``, ``IS_GITHUB_ACTIONS``, ``VERSION_BASE``) and the clock
(``datetime.now``) are set for the call and restored after it.
"""

import contextlib
import os
import subprocess
import sys
import tempfile
from collections.abc import Iterator
from datetime import datetime, timedelta, timezone
from pathlib import Path
from typing import Any, Optional

import numpy as np

from akkudoktoreos.core import version as ver
from parity.case import Case

SEED = 20261212

_FAKE_GIT = b"""#!/bin/sh
d=${0%/*}
for a in "$@"; do printf '%s\\001' "$a" >> "$d/calls"; done
printf '\\002' >> "$d/calls"
[ -f "$d/$1.out" ] && /bin/cat "$d/$1.out"
[ -f "$d/$1.err" ] && /bin/cat "$d/$1.err" >&2
[ -f "$d/$1.code" ] && exit "$(/bin/cat "$d/$1.code")"
exit 0
"""


def _build(tree: list[dict[str, Any]]) -> None:
    """Build the entries of a tree descriptor below the current folder, in their order.

    Each entry has ``kind`` and ``path`` (bytes, relative): ``dir``; ``file`` with ``data``;
    ``symlink`` with ``target`` (bytes); ``mode`` with ``mode`` (an int for ``chmod``);
    ``git`` (the fake git script at ``path``).
    """
    for entry in tree:
        kind, path = entry["kind"], entry["path"]
        if kind == "dir":
            os.makedirs(path, exist_ok=True)
        elif kind == "file":
            with open(path, "wb") as file:
                file.write(entry["data"])
        elif kind == "symlink":
            os.symlink(entry["target"], path)
        elif kind == "mode":
            os.chmod(path, entry["mode"])
        elif kind == "git":
            with open(path, "wb") as file:
                file.write(_FAKE_GIT)
            os.chmod(path, 0o755)  # noqa: S103 - the fake git must run
        else:
            raise ValueError(f"unknown entry {kind}")


def _relative(text: str, root: str) -> str:
    """Return a text with the resolved temporary folder written as ``<tmp>``."""
    return text.replace(root, "<tmp>")


@contextlib.contextmanager
def _in_tree(tree: list[dict[str, Any]]) -> Iterator[str]:
    """Build the tree in a new folder, change into it, yield the resolved folder."""
    previous = os.getcwd()
    with tempfile.TemporaryDirectory(prefix="eos-parity-corever-") as folder:
        root = os.path.realpath(folder)
        os.chdir(root)
        try:
            _build(tree)
            try:
                yield root
            except Exception as error:
                # The same class with the folder written as <tmp> in the message.
                if error.args and isinstance(error.args[0], str):
                    error.args = (_relative(error.args[0], root), *error.args[1:])
                elif isinstance(error, OSError) and error.filename is not None:
                    # A path object stays one: its repr is part of the message.
                    filename = _relative(os.fsdecode(error.filename), root)
                    raise type(error)(
                        error.errno,
                        error.strerror,
                        Path(filename) if isinstance(error.filename, os.PathLike) else filename,
                    ) from None
                raise
        finally:
            # Folders made unreadable by a ``mode`` entry must be removable.
            for dirpath, dirnames, _ in os.walk(root):
                for name in dirnames:
                    with contextlib.suppress(OSError):
                        os.chmod(os.path.join(dirpath, name), 0o755)  # noqa: S103
            os.chdir(previous)


def _rel(path: Path, root: str) -> bytes:
    """Return a path below the folder relative to it, other paths as they are."""
    raw = os.fsencode(path)
    prefix = os.fsencode(root) + b"/"
    return raw[len(prefix) :] if raw.startswith(prefix) else raw


def _paths(paths: list[bytes]) -> list[Path]:
    return [Path(os.fsdecode(path)) for path in paths]


@contextlib.contextmanager
def _patched(**values: Any) -> Iterator[None]:
    """Set module constants of ``version`` and restore them."""
    saved = {name: getattr(ver, name) for name in values}
    try:
        for name, value in values.items():
            setattr(ver, name, value)
        yield
    finally:
        for name, value in saved.items():
            setattr(ver, name, value)


@contextlib.contextmanager
def _path_env(folder: Optional[str]) -> Iterator[None]:
    """Set ``PATH`` to one folder (or to a folder without git) and restore it."""
    saved = os.environ["PATH"]
    try:
        os.environ["PATH"] = folder if folder is not None else "/nonexistent-eos-parity"
        yield
    finally:
        os.environ["PATH"] = saved


def _clock(now: list[int]) -> type[datetime]:
    """Return a ``datetime`` whose ``now(tz)`` is the given UTC wall time."""

    class Clock(datetime):
        @classmethod
        def now(cls, tz: Any = None) -> "Clock":
            year, month, day, hour, minute, second, microsecond = now
            return cls(year, month, day, hour, minute, second, microsecond, tzinfo=tz)

    return Clock


def _calls(root: str, git_folder: str) -> list[list[bytes]]:
    """Return the argument lists the fake git got, paths relative to the folder."""
    try:
        with open(os.path.join(git_folder, "calls"), "rb") as file:
            raw = file.read()
    except FileNotFoundError:
        return []
    prefix = os.fsencode(root) + b"/"
    calls = []
    for call in raw.split(b"\x02")[:-1]:
        args = call.split(b"\x01")[:-1]
        calls.append([a[len(prefix) :] if a.startswith(prefix) else a for a in args])
    return calls


def _datetime(desc: list[Any]) -> datetime:
    """Return a datetime of ``[y, m, d, H, M, S, us, offset_us or None]``."""
    year, month, day, hour, minute, second, microsecond, offset = desc
    tz = None if offset is None else timezone(timedelta(microseconds=offset))
    return datetime(year, month, day, hour, minute, second, microsecond, tzinfo=tz)


def _iso(value: Optional[datetime]) -> Optional[str]:
    """Return ``isoformat()`` of a datetime with the name of its class and zone."""
    if value is None:
        return None
    return f"{value.isoformat()} {value.tzinfo!r}"


# --------------------------------------------------------------------------- wrappers


def is_excluded_dir_each(names: list[str], patterns: list[list[str]]) -> list[list[bool]]:
    """Return ``is_excluded_dir(Path(name), set(p))`` for every name and pattern set."""
    return [[ver.is_excluded_dir(Path(name), set(p)) for p in patterns] for name in names]


def hash_config_tree(
    tree: list[dict[str, Any]],
    paths: list[bytes],
    allowed_suffixes: list[str],
    excluded_dir_patterns: list[str],
    excluded_files: list[bytes],
) -> dict[str, Any]:
    """Return the fields of a ``HashConfig`` built in the tree (sets sorted)."""
    with _in_tree(tree) as root:
        config = ver.HashConfig(
            paths=_paths(paths),
            allowed_suffixes=set(allowed_suffixes),
            excluded_dir_patterns=set(excluded_dir_patterns),
            excluded_files=set(_paths(excluded_files)),
        )
        return {
            "paths": [os.fsencode(p) for p in config.paths],
            "allowed_suffixes": sorted(config.allowed_suffixes),
            "excluded_dir_patterns": sorted(config.excluded_dir_patterns),
            "excluded_files": [_rel(p, root) for p in sorted(config.excluded_files)],
        }


def collect_files_tree(
    tree: list[dict[str, Any]],
    paths: list[bytes],
    allowed_suffixes: list[str],
    excluded_dir_patterns: list[str],
    excluded_files: list[bytes],
) -> list[bytes]:
    """Return ``collect_files`` of a ``HashConfig`` in the tree, relative to it."""
    with _in_tree(tree) as root:
        config = ver.HashConfig(
            paths=_paths(paths),
            allowed_suffixes=set(allowed_suffixes),
            excluded_dir_patterns=set(excluded_dir_patterns),
            excluded_files=set(_paths(excluded_files)),
        )
        return [_rel(p, root) for p in ver.collect_files(config)]


def hash_files_tree(tree: list[dict[str, Any]], files: list[bytes]) -> str:
    """Return ``hash_files`` of paths in the tree."""
    with _in_tree(tree):
        return ver.hash_files(_paths(files))


def hash_tree_tree(
    tree: list[dict[str, Any]],
    paths: list[bytes],
    allowed_suffixes: list[str],
    excluded_dir_patterns: list[str],
    excluded_files: Optional[list[bytes]],
) -> list[Any]:
    """Return ``hash_tree`` in the tree: the digest and the files relative to it."""
    with _in_tree(tree) as root:
        digest, files = ver.hash_tree(
            _paths(paths),
            set(allowed_suffixes),
            set(excluded_dir_patterns),
            None if excluded_files is None else set(_paths(excluded_files)),
        )
        return [digest, [_rel(p, root) for p in files]]


def version_date_utc_of(version_date: list[Any]) -> Optional[str]:
    """Return ``version_date_utc`` of a datetime descriptor as ``_iso``."""
    return _iso(ver.version_date_utc(_datetime(version_date)))


def version_date_digits_of(version_date: list[Any]) -> str:
    """Return ``version_date_digits`` of a datetime descriptor."""
    return ver.version_date_digits(_datetime(version_date))


def format_version_date_file_of(version_date: list[Any]) -> str:
    """Return ``format_version_date_file`` of a datetime descriptor."""
    return ver.format_version_date_file(_datetime(version_date))


def parse_version_date_file_of(content: str) -> Optional[str]:
    """Return ``parse_version_date_file`` as ``_iso``."""
    return _iso(ver.parse_version_date_file(content))


def _git_tree(git: Optional[dict[str, Any]]) -> list[dict[str, Any]]:
    """Return the entries of the fake git: ``{status: [code, out, err], log: ...}``.

    ``None`` puts no git on ``PATH``; ``{"broken": True}`` a git that is not executable.
    """
    if git is None:
        return [{"kind": "dir", "path": b"bin"}]
    if git.get("broken"):
        return [
            {"kind": "dir", "path": b"bin"},
            {"kind": "file", "path": b"bin/git", "data": b"#!/bin/sh\n"},
        ]
    entries: list[dict[str, Any]] = [{"kind": "dir", "path": b"bin"}]
    entries.append({"kind": "git", "path": b"bin/git"})
    for command in ("status", "log"):
        if command in git:
            code, out, err = git[command]
            entries.append(
                {"kind": "file", "path": f"bin/{command}.code".encode(), "data": str(code).encode()}
            )
            entries.append({"kind": "file", "path": f"bin/{command}.out".encode(), "data": out})
            entries.append({"kind": "file", "path": f"bin/{command}.err".encode(), "data": err})
    return entries


@contextlib.contextmanager
def _package(
    tree: list[dict[str, Any]],
    package_root: bytes,
    git: Optional[dict[str, Any]],
    now: list[int],
    is_github_actions: bool,
    version_base: str = ver.VERSION_BASE,
) -> Iterator[tuple[str, Path]]:
    """Build the tree and the fake git, and set the module constants for a package root."""
    with _in_tree(tree + _git_tree(git)) as root:
        package = Path(root) / os.fsdecode(package_root)
        date_file = package / "core" / "_version_date.py"
        with (
            _path_env(os.path.join(root, "bin")),
            _patched(
                DIR_PACKAGE_ROOT=package.resolve(),
                VERSION_DATE_FILE=date_file,
                EXCLUDED_FILES={date_file},
                IS_GITHUB_ACTIONS=is_github_actions,
                VERSION_BASE=version_base,
                datetime=_clock(now),
            ),
        ):
            yield root, package


def newest_commit_or_dirty_datetime_tree(
    tree: list[dict[str, Any]],
    package_root: bytes,
    files: list[bytes],
    git: Optional[dict[str, Any]],
    now: list[int],
    is_github_actions: bool,
) -> list[Any]:
    """Return ``newest_commit_or_dirty_datetime`` as ``_iso`` and the calls of git."""
    with _package(tree, package_root, git, now, is_github_actions) as (root, _):
        result = ver.newest_commit_or_dirty_datetime([Path(root) / os.fsdecode(f) for f in files])
        return [_iso(result), _calls(root, os.path.join(root, "bin"))]


def _long_folder(root: str, length: int) -> str:
    """Return a folder below ``root`` whose absolute path is ``length`` bytes long.

    Its names have at most 199 bytes; the last one takes the rest.
    """
    parts: list[str] = []
    remaining = length - len(root) - 1
    while remaining > 200:
        parts.append("d" * 199)
        remaining -= 200
    parts.append("d" * remaining)
    return "/".join(parts)


def newest_commit_or_dirty_datetime_long_root(
    length: int,
    git: Optional[dict[str, Any]],
    now: list[int],
) -> list[Any]:
    """Return ``newest_commit_or_dirty_datetime([])`` for a package root of ``length`` bytes.

    The folder exists and can be searched; it has no version date file.
    """
    with _in_tree(_git_tree(git)) as root:
        folder = _long_folder(root, length)
        made = ""
        for name in folder.split("/"):
            made = os.path.join(made, name)
            os.mkdir(made)
        package = Path(root) / folder
        if len(os.fsencode(package)) != length:
            raise AssertionError("the folder has the wrong length")
        with (
            _path_env(os.path.join(root, "bin")),
            _patched(
                DIR_PACKAGE_ROOT=package.resolve(),
                VERSION_DATE_FILE=package / "core" / "_version_date.py",
                EXCLUDED_FILES=set(),
                IS_GITHUB_ACTIONS=False,
                datetime=_clock(now),
            ),
        ):
            result = ver.newest_commit_or_dirty_datetime([])
            return [_iso(result), _calls(root, os.path.join(root, "bin"))]


def version_date_hash_tree(
    tree: list[dict[str, Any]],
    package_root: bytes,
    git: Optional[dict[str, Any]],
    now: list[int],
    is_github_actions: bool,
) -> list[Any]:
    """Return ``_version_date_hash`` as ``_iso`` and digest, and the calls of git."""
    with _package(tree, package_root, git, now, is_github_actions) as (root, _):
        date, digest = ver._version_date_hash()
        return [_iso(date), digest, _calls(root, os.path.join(root, "bin"))]


def version_calculate_tree(
    tree: list[dict[str, Any]],
    package_root: bytes,
    version_base: str,
    git: Optional[dict[str, Any]],
    now: list[int],
    is_github_actions: bool,
) -> list[Any]:
    """Return ``_version_calculate`` and the calls of git."""
    with _package(tree, package_root, git, now, is_github_actions, version_base) as (root, _):
        version = ver._version_calculate()
        return [version, _calls(root, os.path.join(root, "bin"))]


def version_of(version_string: Optional[str]) -> dict[str, Optional[str]]:
    """Return ``version()`` with ``__version__`` set to the given value."""
    with _patched(__version__=version_string):
        return ver.version()


_CHILD = """
import json, os, sys
values = json.loads(sys.stdin.read())
os.environ["EOS_BUILD_VERSION"] = values[0]
from akkudoktoreos.core import version
print(json.dumps(version.__version__ == values[0]))
"""


def module_version_accepts(build_version: str) -> bool:
    """Return whether ``__version__`` is ``EOS_BUILD_VERSION`` after a fresh import.

    The import runs in a child interpreter with the variable set (``__version__`` is
    computed when the module is imported).
    """
    import json

    env = {k: v for k, v in os.environ.items() if k != "EOS_BUILD_VERSION"}
    result = subprocess.run(  # noqa: S603 - the interpreter of the recorder
        [sys.executable, "-c", _CHILD],
        input=json.dumps([build_version]),
        capture_output=True,
        text=True,
        check=True,
        env=env,
    )
    return bool(json.loads(result.stdout))


# --------------------------------------------------------------------------- inputs


def _file(path: bytes, data: bytes = b"") -> dict[str, Any]:
    return {"kind": "file", "path": path, "data": data}


def _dir(path: bytes) -> dict[str, Any]:
    return {"kind": "dir", "path": path}


def _link(path: bytes, target: bytes) -> dict[str, Any]:
    return {"kind": "symlink", "path": path, "target": target}


def _mode(path: bytes, mode: int) -> dict[str, Any]:
    return {"kind": "mode", "path": path, "mode": mode}


_ALPHABET = "ab-!*?[]^\\&~|.Z_"


def _random_text(rng: np.random.Generator, length: int) -> str:
    return "".join(_ALPHABET[i] for i in rng.integers(0, len(_ALPHABET), length))


def _sorting_tree() -> list[dict[str, Any]]:
    """Names whose order differs between strings, bytes and path parts."""
    return [
        _dir(b"r"),
        _dir(b"r/a"),
        _dir(b"r/a-b"),
        _dir(b"r/a.b"),
        _file(b"r/a/z.py", b"1"),
        _file(b"r/a-b/y.py", b"2"),
        _file(b"r/a.b/x.py", b"3"),
        _file(b"r/a.py", b"4"),
        _file(b"r/A.PY", b"5"),
        _file(b"r/\xc3\xa9.py", b"6"),
        _file(b"r/\xee\x80\x80.py", b"7"),
        _file(b"r/\xff.py", b"8"),
        _file(b"r/\xed\xa0\x80.py", b"9"),
        _file(b"r/z.Py", b"10"),
        _file(b"r/.hidden.py", b"11"),
        _file(b"r/.py", b"12"),
        _file(b"r/noext", b"13"),
        _file(b"r/trail.", b"14"),
        _file(b"r/x.json", b"15"),
        _file(b"r/x.md", b"16"),
        _file(b"r/x.txt", b"17"),
        _file(b"r/x.py.bak", b"18"),
        _file(b"r/x.JSON", b"19"),
        _file(b"r/\xc4\xb0.P\xc4\xb0", b"20"),
    ]


def _exclusion_tree() -> list[dict[str, Any]]:
    """Excluded folders, files inside them, symbolic links and an excluded file."""
    return [
        _dir(b"p"),
        _dir(b"p/__pycache__"),
        _file(b"p/__pycache__/c.py", b"cache"),
        _dir(b"p/x_generated"),
        _dir(b"p/x_generated/deep"),
        _file(b"p/x_generated/deep/g.py", b"gen"),
        _file(b"p/file_generated", b"not a folder"),
        _file(b"p/file_generated.py", b"a file"),
        _dir(b"p/keep"),
        _file(b"p/keep/k.py", b"keep\r\n"),
        _file(b"p/keep/excluded.py", b"excluded"),
        _link(b"p/keep/link.py", b"k.py"),
        _link(b"p/keep/broken.py", b"missing.py"),
        _link(b"p/linked_generated", b"keep"),
        _link(b"p/linkdir", b"keep"),
        _dir(b"outside"),
        _file(b"outside/o.py", b"outside"),
        _link(b"p/keep/out.py", b"../../outside/o.py"),
        _dir(b"p/a_autosum"),
        _file(b"p/a_autosum/s.json", b"{}"),
        _dir(b"p/__pycache__x"),
        _file(b"p/__pycache__x/n.py", b"not excluded"),
    ]


def _package_tree(extra: Optional[list[dict[str, Any]]] = None) -> list[dict[str, Any]]:
    tree = [
        _dir(b"src"),
        _dir(b"src/akkudoktoreos"),
        _dir(b"src/akkudoktoreos/core"),
        _file(b"src/akkudoktoreos/__init__.py", b""),
        _file(b"src/akkudoktoreos/core/version.py", b"VERSION_BASE = 'x'\n"),
        _file(
            b"src/akkudoktoreos/core/_version_date.py", b'VERSION_DATE = "2026-11-12T14:28:49Z"\n'
        ),
        _file(b"src/akkudoktoreos/data.json", b'{"a": 1}'),
        _dir(b"src/akkudoktoreos/__pycache__"),
        _file(b"src/akkudoktoreos/__pycache__/x.py", b"cache"),
    ]
    return tree + (extra or [])


_NOW = [2026, 12, 12, 9, 30, 15, 123456]
_CLEAN = {"status": [0, b"", b""], "log": [0, b"1789000000\n", b""]}


def _version_cases() -> list[Case]:
    """Cases of the file tree and hash functions."""
    rng = np.random.default_rng(SEED)
    excluded = Case(
        "core/version/is_excluded_dir_each",
        is_excluded_dir_each,
        "is_excluded_dir: fnmatch of the last part of a path against sets of patterns. Fixed "
        "names and patterns for every branch of fnmatch.translate (stars, ?, classes with "
        "ranges, negation, ranges that are merged or empty (also to a lone !), escapes, an unclosed [, set "
        "operators), then random names and patterns over the characters "
        f"{_ALPHABET!r}. Seed {SEED}.",
    )
    names = [
        "", "x__pycache__", "__pycache__", "a_generated", "a_autosum", "x/y_generated",
        "abc", "a-b", "a]b", "a!b", "a[b", "-", "!", "]", "^", "\\", "&", "a\nb", "é", "aé",
        ".", "..", "dir/", "a.b", "[]", "[!]", "ab", "ba", "aaa", "Z", "x",
    ]  # fmt: skip
    patterns = [
        ["*_autosum", "*__pycache__", "*_generated"], [], ["*"], ["?"], ["??"], ["a*"],
        ["*b"], ["a*b"], ["*a*"], ["**b"], ["[ab]"], ["[!ab]"], ["[a-c]*"], ["[c-a]"],
        ["[c-b-a]"], ["[!b-a]"], ["[]a]"], ["[!]a]"], ["[a-]"], ["[--a]"], ["[\\]"],
        ["[a&&b]"], ["[^x]"], ["[[]"], ["["], ["a[b"], ["[!]"], ["[]"], ["[a-c-e]"],
        ["*[!a]*"], ["a\nb"], ["[é-ê]"], ["*.*"], ["[!-a]"], ["[z-a-c]"], ["[z-a!]"],
    ]  # fmt: skip
    excluded.call("fixed names and patterns", names, patterns)
    random_names = [_random_text(rng, int(rng.integers(0, 7))) for _ in range(120)]
    random_patterns = [[_random_text(rng, int(rng.integers(1, 8)))] for _ in range(120)]
    excluded.call("random names and patterns", random_names, random_patterns)

    config = Case(
        "core/version/hash_config_tree",
        hash_config_tree,
        "HashConfig: paths that exist and do not, excluded files resolved through links "
        "and when they do not exist, a link to itself.",
    )
    tree = _exclusion_tree()
    config.call("paths and excluded files", tree, [b"p", b"p/keep/../keep"], [".py"],
                ["*_generated"], [b"p/keep/excluded.py", b"p/keep/link.py", b"missing/x.py",
                                  b"p/linkdir/k.py", b"./p//keep/k.py"])  # fmt: skip
    config.call("a path that does not exist", tree, [b"p", b"nope"], [".py"], [], [])
    config.call("an absolute path that does not exist", tree, [b"/nonexistent-eos/x"], [], [], [])
    config.call("no paths", [], [], [], [], [])
    config.call("a broken link as path", tree, [b"p/keep/broken.py"], [], [], [])
    loop = [*tree, _link(b"p/keep/loop.py", b"loop.py")]
    config.call("a link to itself", loop, [b"p", b"p/keep/loop.py"], [".py"], [], [])
    config.call("a link to itself, excluded", loop, [b"p"], [".py"], [], [b"p/keep/loop.py"])

    collect = Case(
        "core/version/collect_files_tree",
        collect_files_tree,
        "collect_files: excluded folders (also above the root and as links), files in "
        "them, links to files and folders, broken links, suffixes in any case, hidden "
        "files, names whose order as path parts differs from their order as text or bytes "
        "(a/z.py, a-b/y.py, a.b/x.py; é, U+E000, an invalid byte, an encoded surrogate), "
        "two roots that overlap, a root that is a file, an unreadable folder, an excluded "
        "folder that lists but does not open, a link to itself.",
    )
    suffixes = [".py", ".md", ".json"]
    patterns_ = ["*_autosum", "*__pycache__", "*_generated"]
    collect.call("sorting", _sorting_tree(), [b"r"], suffixes, patterns_, [])
    collect.call("sorting, upper-case suffixes", _sorting_tree(), [b"r"], [".py", ".pİ"], [], [])
    collect.call("exclusions", tree, [b"p"], suffixes, patterns_, [b"p/keep/excluded.py"])
    collect.call("exclusions, no patterns", tree, [b"p"], suffixes, [], [])
    collect.call("an excluded root", tree, [b"p/x_generated/deep"], suffixes, patterns_, [])
    collect.call(
        "an excluded root by a link", tree, [b"p/linked_generated"], suffixes, patterns_, []
    )
    collect.call("a root through a link", tree, [b"p/linkdir"], suffixes, patterns_, [])
    collect.call("two roots that overlap", tree, [b"p/keep", b"p"], suffixes, patterns_, [])
    collect.call("a root that is a file", tree, [b"p/keep/k.py"], suffixes, patterns_, [])
    collect.call("the root .", tree, [b"."], suffixes, patterns_, [b"outside/o.py"])
    collect.call("no suffixes", tree, [b"p"], [], patterns_, [])
    collect.call("suffix with no dot", tree, [b"p"], ["py", ""], [], [])
    collect.call(
        "an unreadable folder",
        [*tree, _dir(b"p/locked"), _file(b"p/locked/l.py", b"l"), _mode(b"p/locked", 0o000)],
        [b"p"], suffixes, patterns_, [],
    )  # fmt: skip
    collect.call(
        "a folder that lists but does not open",
        [*tree, _dir(b"p/shut"), _file(b"p/shut/s.py", b"s"), _mode(b"p/shut", 0o444)],
        [b"p"], suffixes, patterns_, [],
    )  # fmt: skip
    collect.call(
        "an excluded folder that lists but does not open",
        [*tree, _dir(b"p/blocked"), _file(b"p/blocked/a.py", b"a"), _mode(b"p/blocked", 0o444)],
        [b"p"], suffixes, [*patterns_, "blocked"], [],
    )  # fmt: skip
    collect.call("a link to itself", loop, [b"p"], suffixes, patterns_, [])

    hashed = Case(
        "core/version/hash_files_tree",
        hash_files_tree,
        "hash_files: SHA-256 of the bytes of the files in their order, files that do not "
        "exist skipped, a file twice, an unreadable file, a folder.",
    )
    files_tree = [_file(b"a", b"alpha\n"), _file(b"b", b"beta\r\n"), _file(b"e", b""),
                  _dir(b"d"), _file(b"locked", b"x"), _mode(b"locked", 0o000)]  # fmt: skip
    hashed.call("no files", files_tree, [])
    hashed.call("in order", files_tree, [b"a", b"b", b"e"])
    hashed.call("reversed", files_tree, [b"b", b"a"])
    hashed.call("twice and missing", files_tree, [b"a", b"missing", b"a"])
    hashed.call("an unreadable file", files_tree, [b"a", b"locked"])
    hashed.call("a folder", files_tree, [b"a", b"d"])
    big = rng.integers(0, 256, 70000, dtype=np.uint8).tobytes()
    hashed.call("a file of 70000 random bytes", [_file(b"big", big)], [b"big"])

    tree_hash = Case(
        "core/version/hash_tree_tree",
        hash_tree_tree,
        "hash_tree: digest and files of a tree, with and without excluded files.",
    )
    tree_hash.call("exclusions", tree, [b"p"], suffixes, patterns_, [b"p/keep/excluded.py"])
    tree_hash.call("no excluded files", tree, [b"p"], suffixes, patterns_, None)
    tree_hash.call("sorting", _sorting_tree(), [b"r"], suffixes, patterns_, [])
    tree_hash.call("a path that does not exist", tree, [b"nope"], suffixes, patterns_, None)
    return [excluded, config, collect, hashed, tree_hash]


def _date_cases() -> list[Case]:
    """Cases of the version date functions."""
    dates = [
        ("naive", [2026, 11, 12, 14, 28, 49, 0, None]),
        ("naive with microseconds", [2026, 11, 12, 14, 28, 49, 999999, None]),
        ("UTC", [2026, 11, 12, 14, 28, 49, 0, 0]),
        ("+05:30", [2026, 1, 1, 2, 0, 0, 0, 19800 * 10**6]),
        ("-01:00 into the next day", [2026, 12, 31, 23, 30, 0, 0, -3600 * 10**6]),
        ("offset with seconds and microseconds", [2026, 6, 1, 0, 0, 0, 5, 3723000001]),
        ("year 1", [1, 2, 3, 4, 5, 6, 0, None]),
        ("year 999", [999, 12, 31, 23, 59, 59, 0, 0]),
        ("year 1 east of UTC", [1, 1, 1, 0, 0, 0, 0, 3600 * 10**6]),
        ("year 9999 west of UTC", [9999, 12, 31, 23, 0, 0, 0, -3600 * 10**6]),
        ("year 9999", [9999, 12, 31, 23, 59, 59, 999999, None]),
    ]
    cases = []
    for name, function in (
        ("version_date_utc_of", version_date_utc_of),
        ("version_date_digits_of", version_date_digits_of),
        ("format_version_date_file_of", format_version_date_file_of),
    ):
        case = Case(
            f"core/version/{name}",
            function,
            f"{name[:-3]} of naive and aware dates, offsets of hours, seconds and "
            "microseconds, years below 1000 and dates that leave the range in UTC.",
        )
        for label, desc in dates:
            case.call(label, desc)
        cases.append(case)

    parse = Case(
        "core/version/parse_version_date_file_of",
        parse_version_date_file_of,
        "parse_version_date_file: the file format, other spacing, lines before, the "
        "forms of fromisoformat, invalid dates, a date out of range in UTC.",
    )
    contents = [
        ("the file format", 'VERSION_DATE = "2026-11-12T14:28:49Z"\n'),
        ("no spaces", 'VERSION_DATE="2026-11-12T14:28:49Z"'),
        ("tabs and newlines around =", 'VERSION_DATE\t\n=\n  "2026-11-12T14:28:49Z"'),
        ("Unicode space", 'VERSION_DATE = "2026-11-12T14:28:49Z"'),
        ("a line before", '# comment\nVERSION_DATE = "2026-11-12"\n'),
        ("indented", '  VERSION_DATE = "2026-11-12"\n'),
        ("a carriage return before", '# c\rVERSION_DATE = "2026-11-12"\n'),
        ("two assignments", 'VERSION_DATE = "bad"\nVERSION_DATE = "2026-11-12"\n'),
        ("naive with fraction", 'VERSION_DATE = "2026-11-12 14:28:49.5"'),
        ("offset", 'VERSION_DATE = "2026-11-12T14:28:49+05:30"'),
        ("offset with seconds", 'VERSION_DATE = "2026-11-12T14:28:49-01:02:03.000004"'),
        ("week date", 'VERSION_DATE = "2026-W46-4T14"'),
        ("compact", 'VERSION_DATE = "20261112T142849Z"'),
        ("invalid", 'VERSION_DATE = "2026-13-12"'),
        ("not a date", 'VERSION_DATE = "now"'),
        ("empty quotes", 'VERSION_DATE = ""'),
        ("a newline inside", 'VERSION_DATE = "2026-11-12\n"'),
        ("no assignment", "nothing here\n"),
        ("empty", ""),
        ("year 1 east of UTC", 'VERSION_DATE = "0001-01-01T00:00:00+01:00"'),
        ("year 9999 west of UTC", 'VERSION_DATE = "9999-12-31T23:59:59-01:00"'),
        ("lower case name", 'version_date = "2026-11-12"'),
    ]
    for label, content in contents:
        parse.call(label, content)
    cases.append(parse)
    return cases


def _git_cases() -> list[Case]:
    """Cases of the functions that run git."""
    newest = Case(
        "core/version/newest_commit_or_dirty_datetime_tree",
        newest_commit_or_dirty_datetime_tree,
        "newest_commit_or_dirty_datetime with a scripted git: a dirty tree (the clock), a "
        "clean one (the commit time), outputs that are not numbers, failing git, no git, a "
        "git that cannot run, invalid UTF-8, timestamps out of range, on GitHub, and the "
        "version date file as fallback (missing, unreadable, invalid); a package root "
        "that is a file, not searchable or missing, and a NUL in a file name.",
    )
    tree = _package_tree()
    pkg = b"src/akkudoktoreos"
    files = [b"src/akkudoktoreos/__init__.py", b"src/akkudoktoreos/data.json"]
    log = lambda text: {"status": [0, b"", b""], "log": [0, text, b""]}  # noqa: E731
    scenarios: list[tuple[str, Any, Any, bool]] = [
        ("dirty", tree, {"status": [0, b" M src/x.py\n", b""]}, False),
        ("only whitespace in status", tree, {"status": [0, b" \n\t\x0c\n", b""], "log": [0, b"1789000000", b""]}, False),
        ("clean", tree, _CLEAN, False),
        ("clean, Unicode digits", tree, log("١٧٨٩٠٠٠٠٠٠\n".encode()), False),
        ("clean, underscores and sign", tree, log(b" +1_789_000_000 \n"), False),
        ("clean, negative", tree, log(b"-1\n"), False),
        ("clean, no output", tree, log(b""), False),
        ("clean, not a number", tree, log(b"abc\n"), False),
        ("clean, year 10000", tree, log(b"253402300800\n"), False),
        ("clean, 2**62", tree, log(b"4611686018427387904\n"), False),
        ("clean, 2**63", tree, log(b"9223372036854775808\n"), False),
        ("clean, invalid UTF-8", tree, log(b"\xff1789000000\n"), False),
        ("clean, invalid UTF-8 on stderr", tree, {"status": [0, b"", b"\xff"], "log": [0, b"1789000000", b""]}, False),
        ("clean, carriage returns", tree, log(b"1789000000\r\n\r"), False),
        ("status fails", tree, {"status": [128, b"", b"fatal: not a git repository\n"]}, False),
        ("log fails", tree, {"status": [0, b"", b""], "log": [1, b"1789000000", b""]}, False),
        ("no git", tree, None, False),
        ("a git that cannot run", tree, {"broken": True}, False),
        ("on GitHub", tree, _CLEAN, True),
        ("no git, no date file", _package_tree()[:4] + _package_tree()[6:], None, False),
        ("no git, invalid date file", tree + [_file(b"src/akkudoktoreos/core/_version_date.py", b"VERSION_DATE = 'x'\n")], None, False),
        ("no git, date file not UTF-8", tree + [_file(b"src/akkudoktoreos/core/_version_date.py", b'VERSION_DATE = "2026-01-01"\n\xff')], None, False),
        ("no git, date file with CRLF", tree + [_file(b"src/akkudoktoreos/core/_version_date.py", b'# x\r\nVERSION_DATE = "2026-01-01"\r\n')], None, False),
        ("no git, date file unreadable", tree + [_mode(b"src/akkudoktoreos/core/_version_date.py", 0)], None, False),
        ("no git, date file is a folder", _package_tree()[:4] + _package_tree()[6:] + [_dir(b"src/akkudoktoreos/core/_version_date.py")], None, False),
        ("no git, date file out of range", tree + [_file(b"src/akkudoktoreos/core/_version_date.py", b'VERSION_DATE = "0001-01-01T00:00:00+01:00"')], None, False),
        ("no git, core folder unreadable", tree + [_mode(b"src/akkudoktoreos/core", 0o600)], None, False),
    ]  # fmt: skip
    for label, scenario_tree, git, gha in scenarios:
        newest.call(label, scenario_tree, pkg, files, git, _NOW, gha)
    newest.call("no files", tree, pkg, [], _CLEAN, _NOW, False)
    # Starting git: the working folder fails before the program, a NUL in an
    # argument is a ValueError the reference catches.
    no_date = _package_tree()[:5] + _package_tree()[6:]
    nul = [b"src/akkudoktoreos/a\x00b"]
    starts: list[tuple[str, Any, bytes, list[bytes]]] = [
        ("package root is a file", tree + [_file(b"pkgfile")], b"pkgfile", files),
        ("package root not searchable", tree + [_mode(pkg, 0o600)], pkg, files),
        ("package root missing", tree, b"missing", files),
        ("a NUL in a file name", tree, pkg, nul),
        ("a NUL in a file name, no date file", no_date, pkg, nul),
        ("a NUL in a file name, package root is a file", tree + [_file(b"pkgfile")], b"pkgfile", nul),
    ]  # fmt: skip
    for label, scenario_tree, root, names in starts:
        newest.call(label, scenario_tree, root, names, _CLEAN, _NOW, False)

    long_root = Case(
        "core/version/newest_commit_or_dirty_datetime_long_root",
        newest_commit_or_dirty_datetime_long_root,
        "newest_commit_or_dirty_datetime with a package root that can be searched and whose "
        "path has 4095 bytes, one less than PATH_MAX: a git that cannot run names 'git', "
        "a git that runs gives the commit time.",
    )
    long_root.call("4095 bytes, a git that cannot run", 4095, {"broken": True}, _NOW)
    long_root.call("4095 bytes, a clean git", 4095, _CLEAN, _NOW)

    date_hash = Case(
        "core/version/version_date_hash_tree",
        version_date_hash_tree,
        "_version_date_hash: the date and the digest of a package tree (the version date "
        "file and __pycache__ left out), and a package root that is not src/akkudoktoreos.",
    )
    date_hash.call("clean", tree, pkg, _CLEAN, _NOW, False)
    date_hash.call("dirty", tree, pkg, {"status": [0, b"?? x\n", b""]}, _NOW, False)
    date_hash.call("not src/akkudoktoreos", tree + [_dir(b"other"), _dir(b"other/akkudoktoreos")],
                   b"other/akkudoktoreos", _CLEAN, _NOW, False)  # fmt: skip
    date_hash.call("a link to the package", tree + [_dir(b"lib"), _link(b"lib/akkudoktoreos", b"../src/akkudoktoreos")],
                   b"lib/akkudoktoreos", _CLEAN, _NOW, False)  # fmt: skip

    calculate = Case(
        "core/version/version_calculate_tree",
        version_calculate_tree,
        "_version_calculate: a development version (date digits and the hash as decimal "
        "digits), a release base, wheel metadata next to the package (METADATA, PKG-INFO, "
        "a file instead of a folder, without Version, continuation lines, a unix-from "
        "line, a body), an sdist PKG-INFO two folders up, a package root not below src "
        "and one without two parents (/akkudoktoreos).",
    )
    base = ver.VERSION_BASE
    calculate.call("development version", tree, pkg, base, _CLEAN, _NOW, False)
    calculate.call(
        "development version, dirty", tree, pkg, base, {"status": [0, b"M\n", b""]}, _NOW, False
    )
    calculate.call("release", tree, pkg, "1.2.3", _CLEAN, _NOW, False)
    calculate.call("a base ending in .dev", tree, pkg, "2.0.0.dev", _CLEAN, _NOW, False)
    wheels: list[tuple[str, list[dict[str, Any]]]] = [
        ("wheel METADATA", [_dir(b"src/akkudoktor_eos-1.0.dist-info"),
                            _file(b"src/akkudoktor_eos-1.0.dist-info/METADATA", b"Metadata-Version: 2.1\nName: akkudoktor-eos\nVersion: 1.0.0\n\nbody\n")]),
        ("wheel PKG-INFO", [_dir(b"src/akkudoktor_eos-1.0.dist-info"),
                            _file(b"src/akkudoktor_eos-1.0.dist-info/PKG-INFO", b"Version: 1.0.1\n")]),
        ("wheel, empty METADATA", [_dir(b"src/akkudoktor_eos-1.0.dist-info"),
                                   _file(b"src/akkudoktor_eos-1.0.dist-info/METADATA", b""),
                                   _file(b"src/akkudoktor_eos-1.0.dist-info/PKG-INFO", b"Version: 1.0.2\n")]),
        ("wheel, no metadata", [_dir(b"src/akkudoktor_eos-1.0.dist-info")]),
        ("wheel as a file", [_file(b"src/akkudoktor_eos-x.dist-info", b"Version: 3.0.0\n")]),
        ("wheel without Version", [_dir(b"src/akkudoktor_eos-1.0.dist-info"),
                                   _file(b"src/akkudoktor_eos-1.0.dist-info/METADATA", b"Name: x\n")]),
        ("wheel, Version after a body line", [_dir(b"src/akkudoktor_eos-1.0.dist-info"),
                                              _file(b"src/akkudoktor_eos-1.0.dist-info/METADATA", b"Name: x\nnot a header\nVersion: 1\n")]),
        ("wheel, continuation lines", [_dir(b"src/akkudoktor_eos-1.0.dist-info"),
                                       _file(b"src/akkudoktor_eos-1.0.dist-info/METADATA", b"Version:  1.2.3 \n  cont\n\tx\nVersion: 2\n")]),
        ("wheel, indented continuation", [_dir(b"src/akkudoktor_eos-1.0.dist-info"),
                                          _file(b"src/akkudoktor_eos-1.0.dist-info/METADATA", b"Version: a\n        b\n          c\n \n")]),
        ("wheel, folded Version", [_dir(b"src/akkudoktor_eos-1.0.dist-info"),
                                   _file(b"src/akkudoktor_eos-1.0.dist-info/METADATA", b"Version:\n  1.2.3\n")]),
        ("wheel, folded Version after blanks and CR", [_dir(b"src/akkudoktor_eos-1.0.dist-info"),
                                                       _file(b"src/akkudoktor_eos-1.0.dist-info/METADATA", b"Version: \t\r\n\t \r\n  2.0\r\n")]),
        ("wheel, shrinking indents", [_dir(b"src/akkudoktoreos-1.0.dist-info"), _dir(b"src/akkudoktor_eos-1.0.dist-info"),
                                      _file(b"src/akkudoktor_eos-1.0.dist-info/METADATA", b"Version: a\n    b\n  c\n")]),
        ("wheel, unix-from and CR", [_dir(b"src/akkudoktor_eos-1.0.dist-info"),
                                     _file(b"src/akkudoktor_eos-1.0.dist-info/METADATA", b"From x\rversion:\t4.5.6\r\n")]),
        ("wheel, header without name", [_dir(b"src/akkudoktor_eos-1.0.dist-info"),
                                        _file(b"src/akkudoktor_eos-1.0.dist-info/METADATA", b" lead\n:x\nFrom y\nVersion: 7\nFrom z\n")]),
        ("wheel, not UTF-8", [_dir(b"src/akkudoktor_eos-1.0.dist-info"),
                              _file(b"src/akkudoktor_eos-1.0.dist-info/METADATA", b"Version: \xff\n")]),
        ("wheel, unreadable METADATA", [_dir(b"src/akkudoktor_eos-1.0.dist-info"),
                                        _file(b"src/akkudoktor_eos-1.0.dist-info/METADATA", b"Version: 9\n"),
                                        _mode(b"src/akkudoktor_eos-1.0.dist-info/METADATA", 0),
                                        _file(b"src/akkudoktor_eos-1.0.dist-info/PKG-INFO", b"Version: 8\n")]),
        ("a name that does not match", [_dir(b"src/akkudoktor_eos.dist-info"), _dir(b"src/akkudoktor-eos-1.dist-info"),
                                        _file(b"src/akkudoktor_eos-1.dist-info.bak", b"Version: 1\n")]),
        ("sdist PKG-INFO", [_file(b"PKG-INFO", b"Metadata-Version: 2.1\nVersion: 0.9.0\n")]),
        ("sdist PKG-INFO and METADATA", [_file(b"PKG-INFO", b"Version: 0.9.0\n"), _file(b"METADATA", b"Version: 0.9.1\n")]),
        ("sdist PKG-INFO is a folder", [_dir(b"PKG-INFO")]),
    ]  # fmt: skip
    for label, extra in wheels:
        calculate.call(label, _package_tree(extra), pkg, base, _CLEAN, _NOW, False)
    calculate.call(
        "a package root not below src",
        [_dir(b"akkudoktoreos")],
        b"akkudoktoreos",
        base,
        _CLEAN,
        _NOW,
        False,
    )
    # An absolute root replaces the folder of the tree: "/" has no wheel metadata, and
    # parents[1] of "/akkudoktoreos" does not exist.
    calculate.call(
        "a package root without two parents", [], b"/akkudoktoreos", base, _CLEAN, _NOW, False
    )

    info = Case(
        "core/version/version_of",
        version_of,
        "version() of version strings: releases, release candidates, development versions "
        "with and without hash, invalid forms, a trailing newline, Unicode digits, None.",
    )
    for text in [
        "0.4.0", "0.4.0rc7", "0.4.0rc7.dev2612111285354784", "0.4.0.dev26121112", "1.2.3.dev12345678abc",
        "0.4.0rc0", "0.4.0rc", "0.4", "0.4.0.dev1234567", "0.4.0.devABCDEF12", "0.4.0\n", "0.4.0\n\n",
        "١.٢.٣", "0.4.0.dev12345678ABC", "", "0.4.0.dev123456789", "x0.4.0", "0.4.0rc10.dev00000000",
    ]:  # fmt: skip
        info.call(repr(text), text)
    info.call("None", None)

    accepts = Case(
        "core/version/module_version_accepts",
        module_version_accepts,
        "__version__ takes EOS_BUILD_VERSION when it is a full version (fullmatch of the "
        "pattern of the module), else the computed one; a fresh import per value.",
    )
    for text in ["0.4.0", "0.4.0rc7", "0.4.0rc7.dev123", "0.4.0.dev1", "dev", "main", "0.4.0rc0",
                 "0.4.0\n", "١.٢.٣", "0.4.0.dev", "0.4.0rc7.dev12a", ""]:  # fmt: skip
        accepts.call(repr(text), text)
    return [newest, long_root, date_hash, calculate, info, accepts]


def record() -> list[Case]:
    """Record the cases of ``akkudoktoreos.core.version``."""
    return [*_version_cases(), *_date_cases(), *_git_cases()]
