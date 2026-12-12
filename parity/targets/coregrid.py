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
    return [backend, values]
