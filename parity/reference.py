"""The Python reference that golden cases are recorded from.

Golden cases are only valid for one state of the Python sources and one set of library
versions. ``check`` refuses to record from anything else, ``describe`` writes that state
into every case.

The sources that count are those Python imports, not those next to the recorder: several
checkouts (git worktrees) share one environment, in which ``akkudoktoreos`` is installed
from one of them. So ``check`` looks up where ``akkudoktoreos`` is imported from and
compares that checkout with the reference commit.

The checks are there to catch accidents: a changed or forgotten file, another checkout or
library version, stale bytecode, a library file that was edited in place. They do not stand
against someone who wants to deceive them; ``parity/README.md`` lists what is not checked.
"""

import base64
import csv
import functools
import hashlib
import importlib.metadata
import importlib.util
import os
import platform
import re
import shutil
import subprocess  # noqa: S404 - runs git with fixed arguments
import sys
import sysconfig
import tomllib
from pathlib import Path
from typing import Any, NamedTuple, Optional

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

# The platform of the reference. The results of the math library (``exp``, ``pow``, ...)
# belong to the C library, so its version is compared like that of a Python library.
SYSTEM = "Linux"
MACHINE = "x86_64"
LIBC = "glibc 2.43"

# How many paths a problem names before it only counts them.
_NAMED_PATHS = 5


class NotTheReferenceError(RuntimeError):
    """The Python environment or the sources are not the reference."""


def _git(
    folder: Path, *arguments: str, standard_input: Optional[str] = None
) -> subprocess.CompletedProcess[str]:
    """Run git in a folder, with an optional text for its standard input."""
    git = shutil.which("git")
    if git is None:
        raise NotTheReferenceError(
            "git is needed to check the sources against the reference commit"
        )
    return subprocess.run(  # noqa: S603 - fixed arguments, no shell
        [git, "-C", str(folder), *arguments],
        input=standard_input,
        capture_output=True,
        text=True,
        check=False,
    )


def _named(paths: list[str]) -> str:
    """Return the first paths of a list and how many more there are."""
    named = ", ".join(paths[:_NAMED_PATHS])
    more = len(paths) - _NAMED_PATHS
    return named if more <= 0 else f"{named} and {more} more"


def checkout_of(path: Path) -> Optional[Path]:
    """Return the root of the git checkout that holds a path, None if there is none."""
    folder = path if path.is_dir() else path.parent
    found = _git(folder, "rev-parse", "--show-toplevel")
    if found.returncode != 0 or not found.stdout.strip():
        return None
    return Path(found.stdout.strip()).resolve()


def reference_tree(root: Path) -> dict[str, str]:
    """Return the files of the pinned paths in the reference commit.

    Args:
        root: The root of a git checkout.

    Returns:
        The hash of the content (git's blob name) of each file, by its path from the root
        with ``/`` between the parts.

    Raises:
        NotTheReferenceError: If git cannot list the commit, e.g. because the checkout does
            not hold it.
    """
    listed = _git(root, "ls-tree", "-r", "-z", COMMIT, "--", *PINNED_PATHS)
    if listed.returncode != 0:
        raise NotTheReferenceError(
            f"git ls-tree of {root} for {COMMIT} failed: {listed.stderr.strip()}"
        )
    tree = {}
    for entry in listed.stdout.split("\0"):
        if entry:
            described, _, path = entry.partition("\t")
            tree[path] = described.split()[2]
    return tree


def _files_outside_the_tree(root: Path, tree: dict[str, str]) -> list[str]:
    """Return the files in the pinned folders that the commit does not hold and git does not ignore."""
    found = []
    for pinned in PINNED_PATHS:
        for folder, _, names in os.walk(root / pinned):
            for name in names:
                path = (Path(folder) / name).relative_to(root).as_posix()
                if path not in tree:
                    found.append(path)
    if not found:
        return []
    # Without the index: with it, git calls no file ignored that was added to it.
    ignored = _git(
        root,
        "check-ignore",
        "--no-index",
        "-z",
        "--stdin",
        standard_input="\0".join(found) + "\0",
    )
    if ignored.returncode not in (0, 1):
        raise NotTheReferenceError(f"git check-ignore of {root} failed: {ignored.stderr.strip()}")
    return sorted(set(found) - set(ignored.stdout.split("\0")))


def checkout_problems(root: Path) -> list[str]:
    """Return how the pinned paths of a checkout differ from the reference commit.

    The files on disk are compared with the commit: the hash of the bytes of every file
    of the commit, and the files that are there in addition. Git's index plays no part, so
    a file that is marked as unchanged there (``git update-index --assume-unchanged``) is
    read like every other, and a change that is only staged does not count: Python reads
    the files, not the index. Whether a file is executable is not compared.

    Args:
        root: The root of a git checkout.

    Returns:
        A line per problem: changed files, missing files, files the commit does not hold
        (those git ignores, such as bytecode folders, are left out), or git failing (e.g.
        because the checkout does not hold the reference commit). Empty if the pinned
        paths equal the reference commit.
    """
    try:
        tree = reference_tree(root)
        extra = _files_outside_the_tree(root, tree)
    except NotTheReferenceError as error:
        return [str(error)]
    present = [path for path in tree if (root / path).is_file()]
    missing = sorted(set(tree) - set(present))
    # The bytes as they are on disk: no conversion of line ends.
    hashed = _git(
        root,
        "hash-object",
        "--no-filters",
        "--stdin-paths",
        standard_input="".join(path + "\n" for path in present),
    )
    if hashed.returncode != 0:
        return [f"git hash-object of {root} failed: {hashed.stderr.strip()}"]
    hashes = hashed.stdout.split()
    if len(hashes) != len(present):
        return [f"git hash-object of {root} named {len(hashes)} of {len(present)} files"]
    changed = [path for path, found in zip(present, hashes, strict=True) if tree[path] != found]
    problems = []
    if changed or missing:
        parts = []
        if changed:
            parts.append(f"changed: {_named(changed)}")
        if missing:
            parts.append(f"missing: {_named(missing)}")
        problems.append(
            f"{', '.join(PINNED_PATHS)} of {root} differ from the reference commit {COMMIT} "
            f"({'; '.join(parts)})"
        )
    if extra:
        problems.append(
            f"files in the reference paths of {root} that the reference commit does not "
            f"hold: {_named(extra)}"
        )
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


def libc() -> str:
    """Return the name and version of the C library, e.g. ``glibc 2.43``."""
    try:
        return os.confstr("CS_GNU_LIBC_VERSION") or ""
    except (ValueError, OSError):
        return " ".join(platform.libc_ver())


def platform_problems() -> list[str]:
    """Return how the operating system, processor or C library differ from the reference."""
    problems = []
    found = {"system": platform.system(), "machine": platform.machine(), "C library": libc()}
    expected = {"system": SYSTEM, "machine": MACHINE, "C library": LIBC}
    for name, value in found.items():
        if value != expected[name]:
            problems.append(f"the {name} is {value!r}, the reference is {expected[name]!r}")
    return problems


def check() -> None:
    """Check that the imported sources, the libraries and the platform are the reference.

    Raises:
        NotTheReferenceError: If ``akkudoktoreos`` is not imported from a checkout whose
            pinned paths equal the reference commit (changed, missing or added files), if
            a library of the lock or Python has another version, if the operating system,
            the processor or the C library are others, or if numpy uses other instruction
            sets.
    """
    problems = []
    if not platform.python_version().startswith(PYTHON + "."):
        problems.append(f"Python is {platform.python_version()}, the reference is {PYTHON}")
    problems += platform_problems()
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


class Recorded(NamedTuple):
    """A file of an installed library, as its ``RECORD`` describes it."""

    library: str
    version: str
    digest: str


def _normalized(name: str) -> str:
    """Return the name of a library as the lock writes it."""
    return re.sub(r"[-_.]+", "-", name).lower()


@functools.cache
def recorded_files() -> dict[str, Recorded]:
    """Return every file of the installed libraries, by its resolved path.

    Read from the ``RECORD`` of each distribution, which holds a hash for every file the
    installer wrote (not for bytecode files and for ``RECORD`` itself).
    """
    files = {}
    for distribution in importlib.metadata.distributions():
        record = distribution.read_text("RECORD")
        if record is None:
            continue  # the project itself, installed as a link to its sources
        library = _normalized(distribution.metadata["Name"])
        version = distribution.version
        base = os.path.realpath(str(distribution.locate_file("")))
        for row in csv.reader(record.splitlines()):
            if row:
                path = os.path.normpath(os.path.join(base, row[0]))
                files[path] = Recorded(library, version, row[1] if len(row) > 1 else "")
    return files


def lock_versions(lock_text: str) -> dict[str, set[str]]:
    """Return the versions of every package of ``uv.lock``, development tools included."""
    versions: dict[str, set[str]] = {}
    for package in tomllib.loads(lock_text)["package"]:
        if "version" in package:
            versions.setdefault(package["name"], set()).add(package["version"])
    return versions


def _digest_of(digest: "hashlib._Hash") -> str:
    """Return a hash in the form ``RECORD`` writes it (base64 for URLs, no padding)."""
    return base64.urlsafe_b64encode(digest.digest()).rstrip(b"=").decode("ascii")


def _digest(path: str, algorithm: str) -> str:
    """Return the hash of a file as ``RECORD`` writes it."""
    digest = hashlib.new(algorithm)
    with open(path, "rb") as file:
        while chunk := file.read(1 << 20):
            digest.update(chunk)
    return _digest_of(digest)


# Files of libraries whose bytes were compared with ``RECORD`` in this process, with the
# size and time of change they had: a recording checks the libraries after every target.
_COMPARED: dict[str, tuple[int, int, bool]] = {}


def _equals_record(path: str, recorded: Recorded) -> bool:
    """Return whether the bytes of a file of a library are those of its ``RECORD``."""
    try:
        status = os.stat(path)
    except OSError:
        return False
    known = _COMPARED.get(path)
    if known is not None and known[:2] == (status.st_size, status.st_mtime_ns):
        return known[2]
    algorithm, _, expected = recorded.digest.partition("=")
    try:
        equal = _digest(path, algorithm) == expected
    except (OSError, ValueError):
        equal = False
    _COMPARED[path] = (status.st_size, status.st_mtime_ns, equal)
    return equal


def library_problems(distributions: set[tuple[str, str]], locked: dict[str, set[str]]) -> list[str]:
    """Return how installed distributions differ from the lock and from what was installed.

    A library can be installed more than once, in folders that are both on the path. So
    the unit is the distribution: the name with the version, as the ``RECORD`` that lists
    a file belongs to it. The version of one installation says nothing about the files of
    another one.

    Args:
        distributions: The name, as the lock writes it, and the version of each
            distribution: for a recording those that own a loaded file.
        locked: The versions of every package of the lock.

    Returns:
        A line per distribution whose version the lock does not hold, and one per
        distribution with files whose bytes are not those of its ``RECORD`` (every file
        with a hash there, loaded or not: extension modules and the libraries they link
        are part of it) or that are missing.
    """
    problems = []
    changed: dict[tuple[str, str], list[str]] = {}
    for path, recorded in recorded_files().items():
        distribution = (recorded.library, recorded.version)
        if distribution not in distributions:
            continue
        if recorded.digest and not _equals_record(path, recorded):
            changed.setdefault(distribution, []).append(path)
    for library, version in sorted(distributions):
        if version not in locked.get(library, set()):
            expected = ", ".join(sorted(locked.get(library, set()))) or "not held"
            problems.append(f"{library} is {version}, in the lock it is {expected}")
        if (library, version) in changed:
            problems.append(
                f"files of {library} {version} are not those that were installed: "
                f"{_named(sorted(changed[library, version]))}"
            )
    return problems


def unchecked_bytecode(source: Path) -> Optional[Path]:
    """Return the bytecode file Python runs for a source without looking at the source.

    Python compares a bytecode file with its source by time and size, or by a hash of the
    source (PEP 552). A file of the second kind can say that it is not to be compared: then
    Python runs it whatever the source holds.

    Args:
        source: A Python source file.

    Returns:
        The cached bytecode file of the source if it is such a file, otherwise None.
    """
    try:
        cached = Path(importlib.util.cache_from_source(str(source)))
        with open(cached, "rb") as file:
            header = file.read(8)
    except (OSError, ValueError, NotImplementedError):
        return None
    if len(header) < 8:
        return None
    flags = int.from_bytes(header[4:8], "little")
    hash_based, compared = bool(flags & 1), bool(flags & 2)
    # Python has no public name for the setting of ``--check-hash-based-pycs``.
    setting = importlib.import_module("_imp").check_hash_based_pycs
    if not hash_based or setting == "always":
        return None
    return cached if setting == "never" or not compared else None


def _is_standard_library(file: Path) -> bool:
    """Return whether a file belongs to the standard library of this Python."""
    for name in ("stdlib", "platstdlib"):
        folder = Path(sysconfig.get_path(name)).resolve()
        if file.is_relative_to(folder):
            return "site-packages" not in file.relative_to(folder).parts
    return False


# The files whose module body Python ran since ``watch_executed``, as their code names
# them, and whether the hook that notes them is installed.
_EXECUTED: set[str] = set()
_WATCHING = False


def _note_executed(event: str, arguments: tuple[Any, ...]) -> None:
    """Note the origin of a module body that Python runs (an audit hook).

    Python reports every code object it executes with ``exec``, which is how every loader
    of a source or bytecode file runs a module, whether or not the module is entered in
    ``sys.modules``.

    The origin is resolved now, while the code runs: a relative name belongs to the
    current folder of this moment, and the file may be gone at the check. A name in
    angle brackets (``<string>``, ``<frozen os>``, numba's ``<dynamic>``) is that of code
    without a file and is not noted.
    """
    if event == "exec" and arguments:
        code = arguments[0]
        name = getattr(code, "co_filename", None)
        if getattr(code, "co_name", None) != "<module>" or not isinstance(name, str):
            return
        if name.startswith("<") and name.endswith(">"):
            return
        try:
            _EXECUTED.add(os.path.realpath(name))
        except (OSError, ValueError):
            # An exception of a hook would reach the code that runs the module.
            _EXECUTED.add(name)


def watch_executed() -> None:
    """Note from now on every file that Python runs as a module, for ``check_loaded``.

    ``sys.modules`` is what is loaded at the moment it is read. A loader can run a file
    and never enter it there (``importlib.util.module_from_spec`` with
    ``loader.exec_module``), or a module can be removed again. The hook stays for the
    life of the process: Python cannot remove one.
    """
    global _WATCHING  # noqa: PLW0603 - the hook is installed once per process
    if not _WATCHING:
        sys.addaudithook(_note_executed)
        _WATCHING = True


def check_loaded() -> None:
    """Check that every module a recording loaded came from the reference.

    ``check`` looks at where ``akkudoktoreos`` is found and at the versions of the
    libraries before the targets run. A target could still import a part of the package,
    or of ``tests``, from elsewhere (a changed ``sys.path``, a checkout with other tests),
    and a library could hold other files than those that were installed. This looks at the
    modules that were loaded. Each one with a file must be one of

    - a file of ``akkudoktoreos`` or ``tests`` that the reference commit holds, in a
      checkout whose pinned paths equal the commit,
    - a file of a distribution that ``uv.lock`` holds in its version (development tools
      included: numba imports ``coverage`` and ``colorama`` where it finds them) and that
      the ``RECORD`` of the distribution lists with the hash of its bytes; all files of
      such a distribution are compared with their hashes, loaded or not. The
      distribution is the one whose ``RECORD`` lists the path of the loaded file: a
      second installation of a library in another folder is judged by its own version,
    - a file of the standard library (its bytes are not compared: it has no ``RECORD``),
    - a file of the recorder (``parity``).

    For the first two kinds an unchecked bytecode file is refused, see
    ``unchecked_bytecode``.

    The modules are those that ``sys.modules`` holds now, and the files that Python ran
    as a module since ``watch_executed`` without keeping them there. Such a file is judged
    like a loaded module if it is still there, and refused if it is not: a file that was
    removed or a module inside an archive cannot be compared with anything. Not seen: a
    module that was run and removed before ``watch_executed``, an extension module that is
    not kept in ``sys.modules``, and text that runs under a generated name (``exec`` of a
    string that a target read from a file is ``<string>``).

    Raises:
        NotTheReferenceError: If a loaded module is none of these.
    """
    problems: list[str] = []
    roots: dict[Path, Optional[Path]] = {}
    trees: dict[Path, Optional[dict[str, str]]] = {}
    distributions: set[tuple[str, str]] = set()
    recorder = Path(__file__).resolve().parent
    recorded = recorded_files()

    def reference_file(file: Path) -> bool:
        """Return whether the reference commit holds a file or folder of a checkout.

        The problems of a checkout are reported once, with the first module from it.
        """
        folder = file if file.is_dir() else file.parent
        if folder not in roots:
            roots[folder] = checkout_of(folder)
        root = roots[folder]
        if root is None:
            return False
        if root not in trees:
            found = checkout_problems(root)
            problems.extend(found)
            trees[root] = None if found else reference_tree(root)
            if found:
                return False
        tree = trees[root]
        if tree is None:
            return True
        relative = file.relative_to(root).as_posix()
        if file.is_dir():
            return any(path.startswith(relative + "/") for path in tree)
        return relative in tree

    def judge(what: str, top: str, file: Path) -> None:
        """Add the problems of a file that ran as a module.

        Args:
            what: The module, for messages.
            top: The name of its top-level package, empty if it has no name.
            file: The resolved path of the file.
        """
        if top in PINNED_MODULES:
            root = checkout_of(file)
            expected = None if root is None else (root / PINNED_MODULES[top] / top).resolve()
            if expected is None or not file.is_relative_to(expected) or not reference_file(file):
                problems.append(f"{what} was loaded from {file}")
                return
        elif str(file) in recorded:
            entry = recorded[str(file)]
            distributions.add((entry.library, entry.version))
            if not entry.digest:
                problems.append(
                    f"{what} was loaded from {file}, for which {entry.library} records no hash"
                )
        elif _is_standard_library(file) or file.is_relative_to(recorder):
            return
        elif not reference_file(file):
            problems.append(
                f"{what} was loaded from {file}, which belongs to no library of the "
                "lock, to the standard library, the recorder or the reference"
            )
            return
        if file.suffix == ".py":
            bytecode = unchecked_bytecode(file)
            if bytecode is not None:
                problems.append(
                    f"{what} runs from the bytecode file {bytecode}, which Python "
                    f"does not compare with {file}"
                )

    judged: set[Path] = set()
    for name, module in sorted(sys.modules.items()):
        top = name.partition(".")[0]
        origin = getattr(module, "__file__", None)
        if origin is None:
            # A namespace package of the reference has folders, no file.
            folders = list(getattr(module, "__path__", [])) if top in PINNED_MODULES else []
            for folder in folders:
                path = Path(folder).resolve()
                root = checkout_of(path)
                expected = None if root is None else (root / PINNED_MODULES[top] / top).resolve()
                if expected is None or not path.is_relative_to(expected):
                    problems.append(f"module {name} was loaded from {path}")
                elif not reference_file(path):
                    problems.append(f"module {name} was loaded from {path}")
            continue
        file = Path(origin).resolve()
        judged.add(file)
        judge(f"module {name}", top, file)
    for file in sorted({Path(origin) for origin in _EXECUTED} - judged):
        if file.is_file():
            judge("a module that sys.modules does not hold", "", file)
        else:
            # The code ran from a place whose bytes cannot be read now.
            problems.append(
                f"a module that sys.modules does not hold was run from {file}, which is no "
                "file now and cannot be checked (a file that was removed, or a module "
                "inside an archive)"
            )
    if distributions:
        lock = (source_checkout() / "uv.lock").read_text(encoding="utf-8")
        problems += library_problems(distributions, lock_versions(lock))
    if problems:
        raise NotTheReferenceError("This is not the Python reference: " + "; ".join(problems) + ".")


def describe() -> dict[str, Any]:
    """Return the reference description written into every case.

    The platform is part of it: the results of the math library (``exp``, ``sin``, ...)
    belong to the C library and processor they were computed with, and those of numpy's
    vector code to the instruction sets numpy uses (``simd``).
    """
    lock = (source_checkout() / "uv.lock").read_bytes()
    return {
        "commit": COMMIT,
        "python": platform.python_version(),
        "lock": hashlib.sha256(lock).hexdigest(),
        "libraries": {name: _installed_version(name) for name in DESCRIBED},
        "platform": {
            "system": platform.system(),
            "machine": platform.machine(),
            "libc": libc(),
            "simd": simd(),
        },
    }
