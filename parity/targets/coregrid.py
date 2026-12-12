"""Golden cases of ``akkudoktoreos.utils.gridinterpolator`` beyond those of eos-scipy.

eos-scipy records the classes of the module, its pickle reader and the bundled table
read from bytes (``parity/golden/scipy/gridinterpolator``). The cases here add
``configured_grid_interpolator_backend`` (with ``get_config`` of ``core/coreabc.py``
replaced by a stand-in for the call and restored after it) and the chain the prediction
runs: the bundled table loaded by its path (relative to the repository, which the
wrappers change into), evaluated with the backend the configuration names.
"""

import contextlib
import os
import struct
import tempfile
from collections.abc import Iterator
from pathlib import Path
from types import SimpleNamespace
from typing import Any

import numpy as np

from akkudoktoreos.core import coreabc
from akkudoktoreos.utils import gridinterpolator as gi
from parity.case import Case

SEED = 20261214

# The checkout of the recorder (the reference may be installed from another one).
_REPOSITORY = Path(__file__).resolve().parents[2]
TABLE = "src/akkudoktoreos/data/regular_grid_interpolator.pkl"


def _config_source(source: str, value: Any) -> Any:
    """Return a ``get_config`` stand-in for a kind of configuration."""

    def get_config() -> Any:
        if source == "raises":
            raise RuntimeError("no configuration")
        if source == "no optimization":
            return SimpleNamespace()
        if source == "enum":
            return SimpleNamespace(
                optimization=SimpleNamespace(
                    self_consumption_interpolator=gi.GridInterpolatorBackend(value)
                )
            )
        return SimpleNamespace(optimization=SimpleNamespace(self_consumption_interpolator=value))

    return get_config


@contextlib.contextmanager
def _configured(source: str, value: Any) -> Iterator[None]:
    """Replace ``coreabc.get_config`` and change into the repository; restore both."""
    saved = coreabc.get_config
    previous = os.getcwd()
    try:
        coreabc.get_config = _config_source(source, value)
        os.chdir(_REPOSITORY)
        yield
    finally:
        coreabc.get_config = saved
        os.chdir(previous)


def configured_grid_interpolator_backend_of(source: str, value: Any) -> str:
    """Return ``str(configured_grid_interpolator_backend())`` for a configuration.

    ``source``: ``value`` (the setting holds ``value`` as it is), ``enum`` (the setting holds
    ``GridInterpolatorBackend(value)``), ``no optimization`` (the configuration has no
    ``optimization``), ``raises`` (``get_config`` raises).
    """
    with _configured(source, value):
        return str(gi.configured_grid_interpolator_backend())


def configured_table_values(table: str, source: str, value: Any, xi: np.ndarray) -> np.ndarray:
    """Load a table by its path and evaluate it with the configured backend at ``xi``.

    As ``prediction/interpolator.py`` does: ``load_grid_interpolator(path)`` and a
    ``SwitchableGridInterpolator`` that asks ``configured_grid_interpolator_backend``.
    """
    with _configured(source, value):
        linear = gi.load_grid_interpolator(Path(table))
        interpolator = gi.SwitchableGridInterpolator(
            linear, gi.configured_grid_interpolator_backend
        )
        return np.asarray(interpolator(xi))


@contextlib.contextmanager
def _tree(files: list[list[Any]]) -> Iterator[str]:
    """Change into a new temporary folder with ``files``; restore the folder afterwards.

    Each entry is ``[name, data]``: ``data`` bytes for a file (its folders are made),
    ``None`` for a folder, ``"bundled"`` for a copy of the bundled table.
    """
    previous = os.getcwd()
    with tempfile.TemporaryDirectory(prefix="eos-parity-coregrid-") as folder:
        os.chdir(folder)
        try:
            for name, data in files:
                if data is None:
                    os.makedirs(name, exist_ok=True)
                    continue
                if os.path.dirname(name):
                    os.makedirs(os.path.dirname(name), exist_ok=True)
                if data == "bundled":
                    data = (_REPOSITORY / TABLE).read_bytes()
                with open(name, "wb") as file:
                    file.write(data)
            yield folder
        finally:
            os.chdir(previous)


def load_grid_interpolator_tree(files: list[list[Any]], source: str, as_path: bool) -> list[int]:
    """Load a table with ``load_grid_interpolator(source)`` in a folder that holds ``files``.

    ``source`` is passed as a str, or as ``Path(source)`` with ``as_path``. Returns the
    lengths of the two axes of the grid.
    """
    with _tree(files):
        linear = gi.load_grid_interpolator(Path(source) if as_path else source)
        return [len(axis) for axis in linear._grid]


def _buffer_dependent(data: bytes) -> bool:
    """Whether loading ``data`` from a file gives another outcome for another buffer size."""

    def outcome(buffering: int) -> str:
        with _tree([["t", data]]), open("t", "rb", buffering=buffering) as file:
            try:
                gi.load_grid_interpolator(file)
            except Exception as error:  # the outcome is what is compared
                return f"{type(error).__name__}: {error}"
            return "loaded"

    return len({outcome(buffering) for buffering in [2, 4096, 65536, 1 << 20]}) > 1


def _frames() -> list[bytes]:
    """Pickles of protocol 4 whose first frame ends before, inside or after one opcode."""
    opcodes = [
        b"J\x01\x00\x00\x00.", b"M\x01\x00.", b"G" + b"\x00" * 8 + b".", b"X\x02\x00\x00\x00ab.",
        b"cnope\nfoo\n.", b"C\x03abc.", b"\x8c\x02ab.",
    ]  # fmt: skip
    pickles = [
        b"\x80\x04\x95" + struct.pack("<Q", length) + opcode
        for opcode in opcodes
        for length in range(len(opcode) + 2)
    ]
    # A frame longer than a buffer of 4096 bytes, cut inside the opcode after a string.
    text = b"\x8c\xff" + b"a" * 255
    body = text * 20 + b"J\x01\x00\x00\x00."
    pickles.append(b"\x80\x04\x95" + struct.pack("<Q", len(text) * 20 + 2) + body)
    return pickles


def _sweep(rng: np.random.Generator) -> np.ndarray:
    """Points on and around the bundled table: random, its nodes, corners and NaN."""
    loaded = gi.load_grid_interpolator(_REPOSITORY / TABLE)
    x, y = (np.asarray(axis, dtype=float) for axis in loaded.grid)
    span_x, span_y = x[-1] - x[0], y[-1] - y[0]
    random = np.column_stack(
        [
            rng.uniform(x[0] - 0.05 * span_x, x[-1] + 0.05 * span_x, 3000),
            rng.uniform(y[0] - 0.05 * span_y, y[-1] + 0.05 * span_y, 3000),
        ]
    )
    nodes = np.array([[a, b] for a in x[::7] for b in y[::11]])
    corners = np.array([[x[0], y[0]], [x[-1], y[-1]], [x[0], y[-1]], [x[-1], y[0]]])
    special = np.array([[np.nan, y[0]], [x[0], np.nan], [np.inf, y[0]], [-0.0, -0.0]])
    return np.vstack([random, nodes, corners, special])


def record() -> list[Case]:
    """Record the cases of ``configured_grid_interpolator_backend`` and the bundled table."""
    backend = Case(
        "core/gridinterpolator/configured_grid_interpolator_backend_of",
        configured_grid_interpolator_backend_of,
        "configured_grid_interpolator_backend for settings of every kind: the two values, "
        "names of other case or with spaces, other types, the enum members, a configuration "
        "without optimization and a get_config that raises (each falls back to scipy).",
    )
    for value in [
        "scipy",
        "numpy",
        "NUMPY",
        "Numpy",
        " numpy",
        "numpy ",
        "",
        "cubic",
        1,
        None,
        0.5,
    ]:
        backend.call(f"value {value!r}", "value", value)
    for value in ["scipy", "numpy"]:
        backend.call(f"enum {value}", "enum", value)
    backend.call("no optimization", "no optimization", None)
    backend.call("get_config raises", "raises", None)

    rng = np.random.default_rng(SEED)
    xi = _sweep(rng)
    values = Case(
        "core/gridinterpolator/configured_table_values",
        configured_table_values,
        "The bundled self-consumption table (src/akkudoktoreos/data/regular_grid_interpolator"
        ".pkl) loaded by its path and evaluated with the configured backend at "
        f"{len(xi)} points: uniform random numbers of default_rng({SEED}) over the table and "
        "5 % beyond each side, every 7th x and 11th y node, the corners, NaN, infinity and "
        "-0.0; and loading paths that do not name a file.",
    )
    for source, value in [
        ("value", "scipy"),
        ("value", "numpy"),
        ("value", "NUMPY"),
        ("raises", None),
    ]:
        values.call(f"{source} {value!r}", TABLE, source, value, xi)
    values.call("missing table", "src/akkudoktoreos/data/missing.pkl", "value", "numpy", xi[:3])
    values.call("folder as table", "src/akkudoktoreos/data", "value", "numpy", xi[:3])
    tree = Case(
        "core/gridinterpolator/load_grid_interpolator_tree",
        load_grid_interpolator_tree,
        "load_grid_interpolator(path) of files: a copy of the bundled table; pickles whose "
        "first frame ends before, inside or after an opcode, which Python reads from a file "
        "without the gaps of a BytesIO when its buffer holds the frame (a label 'depends on "
        "the buffer' marks an outcome that changes with the buffer size: the port refuses "
        "it), by a Path and, for the first three and those that depend on the buffer, by a "
        "str; paths as str and as Path.",
    )
    tree.call("bundled table", [["table", "bundled"]], "table", True)
    for index, data in enumerate(_frames()):
        opcodes = data[11:].hex() if len(data) < 32 else f"{len(data) - 11} bytes"
        label = f"frame {index}: {opcodes} framed {int.from_bytes(data[3:11], 'little')}"
        if _buffer_dependent(data):
            label += ", depends on the buffer"
        tree.call(label, [["table", data]], "table", True)
        # The same file by a path given as str, read the same way.
        if index < 3 or _buffer_dependent(data):
            tree.call(f"{label}, str", [["table", data]], "table", False)
    # A str is opened as it is, a Path as its normalized text.
    for source in [
        "tables/1/",
        "./missing//file",
        "",
        "a\x00b",
        "tables",
        "tables/1",
        "//tables/1",
    ]:
        for as_path in [False, True]:
            kind = "Path" if as_path else "str"
            tree.call(f"{kind} {source!r}", [["tables/1", b"x"]], source, as_path)
    return [backend, values, tree]
