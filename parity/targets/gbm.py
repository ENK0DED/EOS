"""Golden cases of the gradient boosting of the residual-load price forecast.

The reference fits ``sklearn.ensemble.HistGradientBoostingRegressor`` (scikit-learn 1.9.1)
in ``akkudoktoreos.prediction.elecpriceresidualloadcore``: ``StageA.train_month`` with
``GBM_PARAMS`` and ``PriceCurve.curve`` with ``CURVE_PARAMS`` and ``monotonic_cst``. The
cases here record that regressor, as ``rust/crates/eos-gbm`` ports it:

- its parts: bin thresholds, binning and the random draws of the binning subsample,
- fits with the thresholds, every node of every tree and the predictions, so that a
  difference can be located: on the feature matrices the reference builds itself (captured
  from ``StageA.train_month``, ``StageA.predict`` and ``PriceCurve.curve``), on hand-made
  matrices for each branch, and on random sweeps.

All arrays are passed as float64 matrices, as scikit-learn converts the data frames of the
reference. Column names are not part of the cases.
"""

import datetime as dt
import warnings
from collections.abc import Iterator
from contextlib import contextmanager
from typing import Any, Optional
from unittest.mock import patch

import numpy as np
import pandas as pd
import sklearn
from sklearn.ensemble import HistGradientBoostingRegressor
from sklearn.ensemble._hist_gradient_boosting.binning import _BinMapper, _find_binning_thresholds
from sklearn.utils import check_random_state

from akkudoktoreos.prediction import elecpriceresidualloadcore as core
from akkudoktoreos.utils.datetimeutil import to_datetime
from parity.case import Case

SEED = 20261212
SKLEARN_VERSION = "1.9.1"
MAX_BINS = 255

LIBRARY = f"scikit-learn {SKLEARN_VERSION}"


def _rng(stream: int) -> np.random.Generator:
    """Return the generator of one group of cases."""
    return np.random.default_rng([SEED, stream])


# --------------------------------------------------------------------------------------
# The recorded functions
# --------------------------------------------------------------------------------------
def find_binning_thresholds_each(columns: list[np.ndarray], max_bins: int) -> list[np.ndarray]:
    """Return ``_find_binning_thresholds(column, max_bins)`` of each column."""
    return [
        np.asarray(_find_binning_thresholds(column, max_bins), dtype=np.float64)
        for column in columns
    ]


def bin_mapper_fit_transform(X: np.ndarray, random_seed: int) -> dict[str, Any]:
    """Fit the bin mapper of the regressor on ``X`` and bin ``X`` with it.

    Returns:
        The thresholds of each feature, the number of bins of each feature for values that
        are not missing, and the bins of ``X`` (samples by features).
    """
    mapper = _BinMapper(n_bins=MAX_BINS + 1, random_state=random_seed)
    binned = mapper.fit_transform(X)
    return {
        "bin_thresholds": [np.asarray(t, dtype=np.float64) for t in mapper.bin_thresholds_],
        "n_bins_non_missing": mapper.n_bins_non_missing_.astype(np.int64),
        "binned": np.ascontiguousarray(binned),
    }


def random_seed(random_state: int) -> int:
    """Return the seed that ``fit`` derives from ``random_state`` for the bin mapper."""
    rng = check_random_state(random_state)
    return int(rng.randint(np.iinfo(np.uint32).max, dtype="u8"))


def choice(seed: int, population: int, size: int) -> dict[str, Any]:
    """Return the rows the bin mapper draws from ``population`` rows for its thresholds.

    Returns:
        The drawn rows, and the next 32 random bits of the generator after the draw
        (``randint(0, 2**32, dtype=np.uint32)`` returns them unmasked): they show how many
        draws ``choice`` took.
    """
    rng = check_random_state(seed)
    drawn: np.ndarray = rng.choice(population, size, replace=True)
    return {"drawn": drawn, "next_draw": int(rng.randint(0, 2**32, dtype=np.uint32))}


def choice_above_2_63(seed: int, excess: int, size: int) -> dict[str, Any]:
    """Return ``choice(seed, 2**63 + excess, size)``.

    A golden case holds integers of 64 bits with sign only, so the population is passed as
    its distance from 2^63.
    """
    return choice(seed, 2**63 + excess, size)


def choice_of_2_63_rows(
    seed: int, population: int, excess: int, population_above_2_63: bool
) -> dict[str, Any]:
    """Return ``choice(seed, population, 2**63 + excess)``.

    A golden case holds integers of 64 bits with sign only, so the size is passed as its
    distance from 2^63, and so is the population with ``population_above_2_63``.
    """
    if population_above_2_63:
        population += 2**63
    return choice(seed, population, 2**63 + excess)


def bin_mapper_transform(X: np.ndarray, X_transform: np.ndarray, random_seed: int) -> np.ndarray:
    """Fit the bin mapper of the regressor on ``X`` and bin ``X_transform`` with it."""
    mapper = _BinMapper(n_bins=MAX_BINS + 1, random_state=random_seed).fit(X)
    return np.ascontiguousarray(mapper.transform(X_transform))


def _describe(model: Any) -> dict[str, Any]:
    """Return what a fitted regressor holds: baseline, thresholds and all nodes."""
    trees = [predictors[0].nodes for predictors in model._predictors]
    nodes = np.concatenate(trees)
    return {
        "baseline_prediction": float(model._baseline_prediction[0, 0]),
        "bin_thresholds": [
            np.asarray(t, dtype=np.float64) for t in model._bin_mapper.bin_thresholds_
        ],
        # The nodes of all trees one after the other; a tree has ``tree_sizes[i]`` nodes.
        "tree_sizes": np.array([len(tree) for tree in trees], dtype=np.int32),
        "value": nodes["value"].copy(),
        "count": nodes["count"].astype(np.int32),
        "feature_idx": nodes["feature_idx"].astype(np.int32),
        "num_threshold": nodes["num_threshold"].copy(),
        "missing_go_to_left": nodes["missing_go_to_left"].astype(bool),
        "left": nodes["left"].astype(np.int32),
        "right": nodes["right"].astype(np.int32),
        "gain": nodes["gain"].copy(),
        "depth": nodes["depth"].astype(np.int32),
        "is_leaf": nodes["is_leaf"].astype(bool),
        "bin_threshold": nodes["bin_threshold"].astype(np.uint8),
    }


def fit_predict_seeded(
    X: np.ndarray,
    y: np.ndarray,
    X_predict: np.ndarray,
    max_iter: int,
    learning_rate: float,
    max_leaf_nodes: int,
    min_samples_leaf: int,
    l2_regularization: float,
    monotonic_cst: Optional[list[int]],
    random_state: int,
) -> dict[str, Any]:
    """``fit_predict`` with another ``random_state`` than the 0 of the reference."""
    model = HistGradientBoostingRegressor(
        max_iter=max_iter,
        learning_rate=learning_rate,
        max_leaf_nodes=max_leaf_nodes,
        min_samples_leaf=min_samples_leaf,
        l2_regularization=l2_regularization,
        early_stopping=False,
        random_state=random_state,
        monotonic_cst=monotonic_cst,
    )
    model.fit(X, y)
    return {
        **_describe(model),
        "train_prediction": model.predict(X),
        "prediction": model.predict(X_predict),
    }


def fit_predict(
    X: np.ndarray,
    y: np.ndarray,
    X_predict: np.ndarray,
    max_iter: int,
    learning_rate: float,
    max_leaf_nodes: int,
    min_samples_leaf: int,
    l2_regularization: float,
    monotonic_cst: Optional[list[int]] = None,
) -> dict[str, Any]:
    """Fit the regressor as the reference does (``random_state=0``) and predict.

    Returns:
        The fitted model (``_describe``), its predictions for ``X`` (``train_prediction``)
        and for ``X_predict`` (``prediction``).
    """
    return fit_predict_seeded(
        X,
        y,
        X_predict,
        max_iter,
        learning_rate,
        max_leaf_nodes,
        min_samples_leaf,
        l2_regularization,
        monotonic_cst,
        0,
    )


def fit_predict_with_level(
    features: np.ndarray,
    level: np.ndarray,
    y: np.ndarray,
    predict_features: np.ndarray,
    predict_level: np.ndarray,
    max_iter: int,
    learning_rate: float,
    max_leaf_nodes: int,
    min_samples_leaf: int,
    l2_regularization: float,
) -> dict[str, Any]:
    """``fit_predict`` on ``features`` with ``level`` as the last column.

    Stage A fits four targets on the same weather and calendar features and one capacity
    level per target. The split keeps the shared block once in the case file.
    """
    return fit_predict(
        np.column_stack([features, level]),
        y,
        np.column_stack([predict_features, predict_level]),
        max_iter,
        learning_rate,
        max_leaf_nodes,
        min_samples_leaf,
        l2_regularization,
    )


# --------------------------------------------------------------------------------------
# Parts: thresholds, binning, random draws
# --------------------------------------------------------------------------------------
def _threshold_cases() -> list[Case]:
    rng = _rng(1)
    case = Case(
        "gbm/binning/find_binning_thresholds",
        _find_binning_thresholds,
        f"{LIBRARY}. Columns that hit every branch: one value, midpoints of at most 255 "
        "distinct values, percentiles of more, missing values (ignored), only missing "
        "values (raises), duplicated thresholds, infinite values (NaN thresholds, limit "
        "1e300) and positions of percentiles that are whole (mean of two values).",
    )
    normal = rng.normal(size=1000)
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", RuntimeWarning)
        case.call("one value", np.full(40, 3.25), MAX_BINS)
        case.call("one value and missing values", np.array([np.nan, 7.5, 7.5, np.nan]), MAX_BINS)
        case.call("only missing values", np.full(5, np.nan), MAX_BINS)
        case.call("no values", np.array([], dtype=np.float64), MAX_BINS)
        case.call("two values", np.array([2.5, -1.25, 2.5, 2.5]), MAX_BINS)
        case.call("few values of a full mantissa", rng.normal(size=17), MAX_BINS)
        case.call("255 distinct values", rng.permutation(np.repeat(normal[:255], 3)), MAX_BINS)
        case.call("256 distinct values", rng.permutation(np.repeat(normal[:256], 3)), MAX_BINS)
        case.call("256 values", normal[:256].copy(), MAX_BINS)
        case.call("1000 values", normal.copy(), MAX_BINS)
        with_missing = normal.copy()
        with_missing[rng.random(1000) < 0.3] = np.nan
        case.call("1000 values, 30 % missing", with_missing, MAX_BINS)
        case.call("510 values: whole positions", rng.normal(size=510), MAX_BINS)
        case.call("2550 values: whole positions", rng.normal(size=2550), MAX_BINS)
        # Neighbours of other magnitudes: numpy's mean of two values, b - (b - a) * 0.5,
        # rounds in another way than (a + b) / 2.
        powers = 2.5 ** np.arange(255.0) * rng.uniform(1.0, 1.3, size=255)
        scales = rng.permutation(np.concatenate([-powers, powers]))
        case.call("510 values of 255 magnitudes: whole positions", scales, MAX_BINS)
        zeros = np.round(rng.gamma(0.3, 200.0, size=3000))
        case.call("many equal values: duplicated thresholds", zeros, MAX_BINS)
        neighbours = np.nextafter(1.0, 2.0) ** np.arange(60.0)
        case.call("neighbouring floats: equal midpoints", neighbours, MAX_BINS)
        case.call("midpoint overflows", np.array([1e308, 1.7e308, -1.7e308, 3.0]), MAX_BINS)
        case.call("infinite values, few", np.array([1.0, np.inf, -np.inf, 2.0, np.nan]), MAX_BINS)
        infinite = rng.normal(size=1000)
        infinite[:10] = np.inf
        infinite[10:20] = -np.inf
        case.call("infinite values, many", infinite, MAX_BINS)
        # 301 values: the first percentile lies between the -inf and the next value, where
        # b - (b - a) * 0 is NaN. The thresholds are distinct, so np.unique does not move the
        # NaN to the end. (600 values are drawn to keep the stream of the later calls.)
        one_infinite = rng.normal(size=600)[:301]
        one_infinite[5] = -np.inf
        case.call("one infinite value: a NaN threshold stays first", one_infinite, MAX_BINS)
        case.call("fewer bins: 3", rng.normal(size=50), 3)
        case.call("fewer bins: 16, percentiles", rng.normal(size=333), 16)

    sweep = Case(
        "gbm/binning/find_binning_thresholds_each",
        find_binning_thresholds_each,
        f"{LIBRARY}. Random columns (seed {SEED}, stream 1) of 2 to 5100 values: normal "
        "values of a full mantissa, rounded values with repetitions, integers, and values "
        "with missing ones. Sizes around multiples of 255 make the positions of the "
        "percentiles whole or nearly whole.",
    )
    columns = []
    sizes = [2, 3, 31, 254, 255, 256, 257, 300, 509, 510, 511, 765, 1020, 1275, 2551, 5100]
    for position, size in enumerate(sizes):
        # All four kinds for the small sizes, two of them in turn for the larger ones.
        kinds = range(4) if size < 300 else (position % 2, 2 + position % 2)
        for kind in kinds:
            if kind == 0:
                column = rng.normal(size=size)
            elif kind == 1:
                column = np.round(rng.normal(scale=30.0, size=size), 1) + 0.0
            elif kind == 2:
                column = rng.integers(0, 400, size=size).astype(np.float64)
            else:
                column = rng.gamma(2.0, 3.0, size=size)
                column[rng.random(size) < 0.2] = np.nan
                if np.isnan(column).all():
                    column[0] = 1.5
            columns.append(column)
    sweep.call(f"{len(columns)} columns", columns, MAX_BINS)
    return [case, sweep]


def _table(rng: np.random.Generator, samples: int) -> np.ndarray:
    """Return a matrix with one column of each kind of feature the regressor meets."""
    columns = [
        rng.normal(size=samples),  # full mantissa
        np.round(rng.normal(scale=8.0, size=samples), 1) + 0.0,  # repetitions
        rng.integers(0, 24, size=samples).astype(np.float64),  # few values
        np.full(samples, 4.5),  # constant
        np.where(rng.random(samples) < 0.3, np.nan, -2.0),  # constant or missing
        np.where(rng.random(samples) < 0.15, np.nan, rng.gamma(2.0, 50.0, size=samples)),
        np.maximum(np.round(rng.normal(scale=100.0, size=samples)), 0.0),  # half of it 0
    ]
    return np.column_stack(columns)


def _bin_mapper_case() -> Case:
    rng = _rng(2)
    case = Case(
        "gbm/binning/bin_mapper_fit_transform",
        bin_mapper_fit_transform,
        f"{LIBRARY}. Matrices (seed {SEED}, stream 2) with columns of a full mantissa, "
        "with repetitions, few values, a constant, a constant with missing values, values "
        "with missing values and many zeros. With more than 200 000 rows the thresholds "
        "come from 200 000 rows drawn by numpy's legacy RandomState: those matrices repeat "
        "a block of rows (997 or 1013 rows), so that the drawn rows decide the thresholds.",
    )
    case.call("12 rows", _table(rng, 12), 0)
    case.call("700 rows", _table(rng, 700), 0)
    case.call("1500 rows", _table(rng, 1500), 12345)
    block = np.column_stack([rng.normal(size=997), np.round(rng.normal(size=997), 2) + 0.0])
    block[rng.random(997) < 0.1, 1] = np.nan
    case.call("200 000 rows: all rows", np.resize(block, (200_000, 2)), 2357136044)
    case.call("200 001 rows: a sample", np.resize(block, (200_001, 2)), 2357136044)
    case.call("200 001 rows: a sample, other seed", np.resize(block, (200_001, 2)), 7)
    wide = rng.normal(size=(1013, 1))
    case.call("260 000 rows: a sample", np.resize(wide, (260_000, 1)), 4294967294)
    case.call("no rows", np.zeros((0, 2)), 0)
    case.call("no columns", np.zeros((2, 0)), 0)
    case.call("no rows and no columns", np.zeros((0, 0)), 0)
    return case


def _bin_mapper_transform_case() -> Case:
    case = Case(
        "gbm/binning/bin_mapper_transform",
        bin_mapper_transform,
        f"{LIBRARY}. The bin mapper fitted on one matrix bins another one: of the same "
        "number of columns, of fewer and of more (ValueError), without rows or columns "
        "(ValueError of check_array without an estimator name).",
    )
    X = np.column_stack([np.arange(12.0), np.arange(12.0) % 3, np.full(12, np.nan)])
    X[[2, 7], 0] = np.nan
    X[0, 2] = 1.5
    other = np.column_stack([np.arange(-2.0, 22.0, 2.0), np.full(12, 1.0), np.full(12, np.nan)])
    case.call("same columns", X, other, 0)
    case.call("one column fitted, two passed", X[:, :1], other[:, :2], 0)
    case.call("three columns fitted, two passed", X, other[:, :2], 0)
    case.call("no rows", X, other[:0], 0)
    case.call("no columns", X, other[:, :0], 0)
    case.call("no rows and fewer columns", X, other[:0, :1], 0)
    return case


def _random_cases() -> list[Case]:
    seeds = Case(
        "gbm/random/random_seed",
        random_seed,
        "numpy's legacy RandomState: the first draw below 2^32 - 1 for several seeds, as "
        "fit derives the seed of the bin mapper from random_state.",
    )
    # The first draws of the last four seeds are 2^32 - 1, which the bound rejects.
    for random_state in (
        0, 1, 2, 42, 2357136044, 2**32 - 1, 726175548, 2855577693, 3616711188, 4029690477,
    ):  # fmt: skip
        seeds.call(f"random_state {random_state}", random_state)
    draws = Case(
        "gbm/random/choice",
        choice,
        "numpy's legacy RandomState.choice with replacement, and the next 32 random bits "
        "after it: populations that are a power of two, one below, one above, one row (no "
        "draws), none (ValueError unless nothing is drawn), no draws, more draws than one "
        "state of the generator holds (624 words), and populations of more than 32 bits, "
        "which take draws of 64 bits.",
    )
    for seed, population, size in (
        (2357136044, 200_001, 1500),
        (0, 1, 5),
        (1, 2, 40),
        (2, 3, 40),
        (3, 1024, 700),
        (4, 1023, 700),
        (5, 1025, 700),
        (6, 2**31 + 5, 50),
        (2**32 - 1, 2**32, 50),
        (0, 0, 0),
        (0, 0, 1),
        (0, 5, 0),
        (0, 2**32 + 1, 1),
        (7, 2**32 - 1, 40),
        (8, 2**32 + 1, 40),
        (9, 2**32 + 2, 40),
        (10, 2**33, 40),
        (11, 2**33 + 12345, 700),
        (12, 3 * 2**40 + 7, 40),
        (13, 2**62 + 1, 40),
        (14, 2**63 - 1, 40),
        # Sizes numpy refuses before it allocates: 8 bytes per row above 2^63 - 1 bytes.
        (0, 2, 2**60),
        (0, 1, 2**60),
        (0, 2, 2**63 - 1),
        (0, 0, 2**60),
    ):
        draws.call(f"seed {seed}, {size} of {population}", seed, population, size)
    above = Case(
        "gbm/random/choice_above_2_63",
        choice_above_2_63,
        "numpy's legacy RandomState.choice with replacement from 2^63 + excess rows: 2^63 "
        "is the largest population of int64 draws, above it numpy raises ValueError.",
    )
    for seed, excess, size in (
        (15, 0, 40),
        (16, 1, 3),
        (17, 2**62, 1),
        (18, 1, 0),
        # The population is refused before the size.
        (19, 1, 2**60),
    ):
        above.call(f"seed {seed}, {size} of 2^63 + {excess}", seed, excess, size)
    sizes = Case(
        "gbm/random/choice_of_2_63_rows",
        choice_of_2_63_rows,
        "numpy's legacy RandomState.choice with replacement of 2^63 + excess rows: more "
        "than the largest size of an array, a ValueError unless the population is refused "
        "first.",
    )
    for population, excess in ((2, 0), (2, 2**63 - 1), (1, 0), (0, 0)):
        sizes.call(f"2^63 + {excess} of {population}", 0, population, excess, False)
    sizes.call("2^63 of 2^63 + 1", 0, 1, 0, True)
    return [seeds, draws, above, sizes]


# --------------------------------------------------------------------------------------
# Fits on hand-made matrices: one call per branch
# --------------------------------------------------------------------------------------
def _target(rng: np.random.Generator, X: np.ndarray) -> np.ndarray:
    """Return a target that depends on the columns of ``_table`` and on missing values."""
    filled = np.nan_to_num(X, nan=0.0)
    target: np.ndarray = (
        2.0 * filled[:, 0]
        + 0.1 * filled[:, 1] ** 2
        + np.sin(filled[:, 2])
        + 5.0 * np.isnan(X[:, 4])
        + 0.01 * filled[:, 5]
        - 3.0 * np.isnan(X[:, 5])
        + rng.normal(scale=0.5, size=len(X))
    )
    return target


def _branch_case() -> Case:
    rng = _rng(3)
    case = Case(
        "gbm/regressor/fit_predict/branches",
        fit_predict,
        f"{LIBRARY}. One fit per branch of the grower and the splitter (seed {SEED}, "
        "stream 3): a root that is a leaf, a target without gain, constant features, "
        "missing values in the training data and only in the data to predict, the limit "
        "of leaves, monotonic constraints, ties of gains, gradients whose sums depend on the "
        "order of the samples, every ValueError, an InvalidParameterError for each "
        "parameter the reference sets (the first invalid one in alphabetical order, before "
        "any check of the data), and inputs that tell apart changes of the port: signs of "
        "zeros, midpoints that overflow or underflow, a binary search over a NaN threshold "
        "and a gain whose last bits depend on how the right gradient sum is formed.",
    )
    X = _table(rng, 600)
    y = _target(rng, X)
    X_predict = _table(rng, 80)
    X_predict[::7, 0] = np.nan  # missing where the training data has none
    X_predict[::5, 3] = np.nan
    X_predict[3, :] = np.nan
    X_predict[5, 0] = np.inf
    X_predict[6, 0] = -np.inf

    case.call(
        "root is a leaf: 30 rows, 20 per leaf", X[:30], y[:30], X_predict, 5, 0.1, 31, 20, 0.0
    )
    case.call(
        "root is split once: 40 rows, 20 per leaf", X[:40], y[:40], X_predict, 5, 0.1, 31, 20, 0.0
    )
    case.call("constant target", X[:200], np.full(200, 1.75), X_predict, 4, 0.1, 31, 20, 1.0)
    case.call("target of zeros", X[:200], np.zeros(200), X_predict, 4, 0.1, 31, 20, 1.0)
    case.call(
        "target of negative zeros", X[:200], np.full(200, -0.0), X_predict, 2, 0.1, 31, 20, 1.0
    )
    case.call("one row", X[:1], y[:1], X_predict, 3, 0.1, 31, 1, 0.0)
    case.call("two rows, one per leaf", X[:2], y[:2], X_predict, 3, 0.5, 31, 1, 0.0)
    case.call(
        "constant features only", X[:100, 3:4], y[:100], X_predict[:, 3:4], 3, 0.1, 31, 5, 0.0
    )
    case.call(
        "constant feature with missing values only",
        X[:300, 4:5],
        y[:300],
        X_predict[:, 4:5],
        6,
        0.3,
        31,
        5,
        0.0,
    )
    case.call("all kinds of features", X, y, X_predict, 30, 0.1, 31, 20, 0.0)
    case.call("all kinds of features, regularized", X, y, X_predict, 30, 0.06, 31, 50, 1.0)
    case.call("limit of 2 leaves", X, y, X_predict, 12, 0.3, 2, 20, 0.5)
    case.call("limit of 3 leaves", X, y, X_predict, 12, 0.3, 3, 20, 0.5)
    case.call(
        "limit of 8 leaves: waiting nodes become leaves", X, y, X_predict, 12, 0.3, 8, 20, 1.0
    )
    case.call("one sample per leaf, 500 leaves", X[:300], y[:300], X_predict, 3, 1.0, 500, 1, 0.0)
    case.call("learning rate 1", X, y, X_predict, 6, 1.0, 16, 10, 0.0)
    for label, constraints in (
        ("increasing in feature 0", [1, 0, 0, 0, 0, 0, 0]),
        ("decreasing in feature 0", [-1, 0, 0, 0, 0, 0, 0]),
        ("mixed", [1, -1, 0, 0, 1, -1, 1]),
        ("all 0", [0, 0, 0, 0, 0, 0, 0]),
    ):
        case.call(f"monotonic: {label}", X, y, X_predict, 20, 0.1, 8, 20, 1.0, constraints)
    case.call(
        "monotonic: against the data", X, -y, X_predict, 10, 0.1, 31, 20, 1.0, [1, 0, 0, 0, 1, 1, 0]
    )

    # Ties: integer features that repeat each other and a target of small integers.
    ties = rng.integers(0, 4, size=(400, 2)).astype(np.float64)
    ties = np.column_stack([ties, ties[:, 0], 3.0 - ties[:, 1], ties[:, 0] + ties[:, 1]])
    ties_y = ties[:, 0] + 2.0 * ties[:, 1]
    case.call(
        "ties of gains between features and nodes",
        ties,
        ties_y,
        ties[:50].copy(),
        8,
        0.5,
        6,
        5,
        0.0,
    )
    case.call("ties of gains, 31 leaves", ties, ties_y, ties[:50].copy(), 8, 0.5, 31, 5, 0.0)
    doubled = np.concatenate([X[:150], X[:150], X[:150]])
    case.call(
        "every row three times",
        doubled,
        np.concatenate([y[:150]] * 3),
        X_predict,
        10,
        0.2,
        31,
        20,
        0.0,
    )
    distinct = np.column_stack(
        [rng.permutation(np.arange(510.0) % 255), rng.permutation(np.arange(510.0) % 256)]
    )
    case.call(
        "features of 255 and 256 distinct values",
        distinct,
        np.sin(distinct[:, 0] / 20.0) + distinct[:, 1],
        distinct[:60] + 0.5,
        10,
        0.2,
        31,
        5,
        0.0,
    )
    infinite = X[:300].copy()
    infinite[:5, 0] = np.inf
    infinite[5:9, 0] = -np.inf
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", RuntimeWarning)
        case.call("infinite feature values", infinite, y[:300], X_predict, 6, 0.2, 31, 5, 0.0)
    # Gradient sums that round. The gradients are float32 (24 significant bits) and their
    # sums float64 (53 bits), so a sum of n terms is exact while its terms span fewer than
    # about 29 - log2(n) binary orders of magnitude: both the spread of the terms and their
    # number count. Here the
    # scale of the target follows feature 1: once the trees have separated the scales, the
    # residuals of each scale are small on their own scale, and the bins of features 0 and 2
    # sum residuals of all scales. Then the order of the samples in a sum, the pairwise sum
    # of the root and the choice of the child whose histogram is a difference all decide
    # the last bits.
    for rows, min_samples_leaf in ((600, 5), (240, 2)):
        mixed = np.column_stack(
            [
                rng.integers(0, 4, size=rows).astype(np.float64),
                rng.integers(0, 6, size=rows).astype(np.float64),
                np.round(rng.normal(size=rows), 1) + 0.0,
            ]
        )
        scaled = rng.normal(size=rows) * 10.0 ** (3.0 * mixed[:, 1] - 6.0)
        case.call(
            f"gradient sums round: targets of six scales, {rows} rows",
            mixed,
            scaled,
            mixed[:40].copy(),
            12,
            1.0,
            31,
            min_samples_leaf,
            0.0,
        )

    # Children of equal size while the sums round: the histogram of the right child is
    # built from its samples and the one of the left child is the difference. Every row is
    # there twice, with feature 3 and the sign of the target telling the copies apart, so
    # that a split on feature 3 halves a node.
    half = np.column_stack([mixed[:150], np.zeros(150)])
    twice = np.concatenate([half, half + np.array([0.0, 0.0, 0.0, 1.0])])
    size = np.abs(rng.normal(size=150)) * 10.0 ** (3.0 * half[:, 1] - 6.0)
    order = rng.permutation(300)
    case.call(
        "gradient sums round: children of equal size",
        twice[order],
        np.concatenate([-size, size])[order],
        twice[:40],
        6,
        1.0,
        31,
        3,
        0.0,
    )

    # Nodes of exactly the same gain wait for their split when the limit of leaves ends the
    # tree: which of them is split is the order of Python's heapq. All sums are whole
    # numbers here: y = ±(100 ± (10 ± 1)) with the signs from the three features, 16 rows
    # for each combination.
    signs = np.array([[a, b, c] for a in (-1.0, 1.0) for b in (-1.0, 1.0) for c in (-1.0, 1.0)])
    signs = rng.permutation(np.repeat(signs, 16, axis=0))
    mirrored = signs[:, 0] * (100.0 + signs[:, 1] * (10.0 + signs[:, 2]))
    for leaves in (3, 4, 5, 6, 7, 8):
        case.call(
            f"nodes of equal gain at the limit of {leaves} leaves",
            signs,
            mirrored,
            signs[:32].copy(),
            2,
            1.0,
            leaves,
            16,
            0.0,
        )
    huge = X[:200].copy()
    huge[:, 0] *= 1e300
    case.call(
        "huge feature values and targets", huge, y[:200] * 1e150, X_predict, 4, 0.2, 31, 5, 0.0
    )

    # Every ValueError.
    with_nan = y.copy()
    with_nan[17] = np.nan
    case.call("target with NaN", X, with_nan, X_predict, 2, 0.1, 31, 20, 0.0)
    with_inf = y.copy()
    with_inf[17] = -np.inf
    case.call("target with infinity", X, with_inf, X_predict, 2, 0.1, 31, 20, 0.0)
    with_inf[3] = np.nan
    case.call("target with NaN and infinity", X, with_inf, X_predict, 2, 0.1, 31, 20, 0.0)
    case.call(
        "target with NaN and another length", X, with_nan[:50], X_predict, 2, 0.1, 31, 20, 0.0
    )
    case.call("more targets than rows", X[:50], y[:51], X_predict, 2, 0.1, 31, 20, 0.0)
    case.call("fewer targets than rows", X[:50], y[:49], X_predict, 2, 0.1, 31, 20, 0.0)
    case.call("no rows", X[:0], y[:0], X_predict, 2, 0.1, 31, 20, 0.0)
    case.call("no features", X[:50, :0], y[:50], X_predict[:, :0], 2, 0.1, 31, 20, 0.0)
    empty = X[:100].copy()
    empty[:, 1] = np.nan
    case.call("a feature of missing values only", empty, y[:100], X_predict, 2, 0.1, 31, 20, 0.0)
    case.call("fewer constraints than features", X, y, X_predict, 2, 0.1, 31, 20, 0.0, [1, 0, 0])
    case.call("predict with fewer features", X, y, X_predict[:, :6], 2, 0.1, 31, 20, 0.0)
    case.call("predict with more features", X[:, :6], y, X_predict, 2, 0.1, 31, 20, 0.0)
    case.call("predict without rows", X, y, X_predict[:0], 2, 0.1, 31, 20, 0.0)
    _invalid_parameter_calls(case, X[:40], y[:40], X_predict)
    _missed_change_calls(case)
    return case


def _invalid_parameter_calls(
    case: Case, X: np.ndarray, y: np.ndarray, X_predict: np.ndarray
) -> None:
    """Record fits with parameters outside their ranges: InvalidParameterError.

    scikit-learn checks the parameters in the alphabetical order of their names before it
    looks at the data, and reports the first one that fails. The message ends with the
    ``repr`` of the value, so the values include every form of a float's ``repr``.
    """
    # max_iter, learning_rate, max_leaf_nodes, min_samples_leaf, l2_regularization
    valid = (1, 0.1, 2, 1, 0.0)

    def invalid(label: str, *, data: Optional[tuple[Any, ...]] = None, **wrong: Any) -> None:
        names = ("max_iter", "learning_rate", "max_leaf_nodes", "min_samples_leaf")
        settings = dict(zip((*names, "l2_regularization"), valid, strict=True))
        settings.update(wrong)
        X_fit, y_fit, X_to_predict, constraints = data or (X, y, X_predict, None)
        case.call(label, X_fit, y_fit, X_to_predict, *settings.values(), constraints)

    inf, nan = float("inf"), float("nan")
    # Floats whose exact value lies in the middle of two shortest strings: ``repr`` takes
    # the even last digit (...0.2, ...312, ...312), in positional and scientific notation.
    ties = (-1000000000000000.25, -65537 * 2.0**-17, -129 * 2.0**-21)
    for value in (-1.0, nan, inf, -inf, -1e-05, -5e-324, *ties):
        invalid(f"l2_regularization {value!r}", l2_regularization=value)
    invalid("l2_regularization -0.0 is valid", l2_regularization=-0.0)
    for value in (
        0.0, -0.0, -1.0, nan, inf, -inf, -0.0001, -1e-05, -1.5e-05, -0.1, -123.456,
        -9999999999999998.0, -1e16, -1.2345e16, -1e22, -5e-324, -2.2250738585072014e-308,
        -1.7976931348623157e308, *ties,
    ):  # fmt: skip
        invalid(f"learning_rate {value!r}", learning_rate=value)
    invalid("learning_rate 5e-324 is valid", learning_rate=5e-324)
    invalid("max_iter 0", max_iter=0)
    invalid("max_leaf_nodes 1", max_leaf_nodes=1)
    invalid("max_leaf_nodes 0", max_leaf_nodes=0)
    invalid("min_samples_leaf 0", min_samples_leaf=0)
    every: dict[str, Any] = dict(
        max_iter=0, learning_rate=0.0, max_leaf_nodes=1, min_samples_leaf=0, l2_regularization=-1.0
    )
    invalid("all five invalid: l2_regularization first", **every)
    every.pop("l2_regularization")
    invalid("four invalid: learning_rate first", **every)
    every.pop("learning_rate")
    invalid("three invalid: max_iter first", **every)
    every.pop("max_iter")
    invalid("two invalid: max_leaf_nodes first", **every)
    with_nan = y.copy()
    with_nan[3] = np.nan
    invalid("max_iter 0 and no rows", data=(X[:0], y[:0], X_predict, None), max_iter=0)
    invalid("learning_rate nan and no features", data=(X[:, :0], y, X_predict[:, :0], None),
            learning_rate=nan)  # fmt: skip
    invalid("min_samples_leaf 0 and a target with NaN", data=(X, with_nan, X_predict, None),
            min_samples_leaf=0)  # fmt: skip
    invalid("max_leaf_nodes 1 and fewer constraints", data=(X, y, X_predict, [1, 0]),
            max_leaf_nodes=1)  # fmt: skip
    invalid("l2_regularization inf and fewer features to predict",
            data=(X, y, X_predict[:, :2], None), l2_regularization=inf)  # fmt: skip


def _missed_change_calls(case: Case) -> None:
    """Record fits that tell apart changes of the port the other calls let through.

    Each call holds the input of a finding of the review of the port (M3 a to f): signs of
    zeros, midpoints that underflow or overflow, and sums whose last bits differ.
    """
    with warnings.catch_warnings():
        # Overflows of the midpoints and of the means of the targets are intended.
        warnings.simplefilter("ignore", RuntimeWarning)
        _record_missed_changes(case)


def _record_missed_changes(case: Case) -> None:
    """Record the calls of ``_missed_change_calls``."""
    single_tree = (1, 0.1, 2, 1, 0.0)
    rows = np.array([[0.0], [1.0], [2.0]])
    case.call(
        "sign of zero: 0.0 + baseline in predict",
        rows, np.array([-1.0, 1.0, -5e-324]), rows.copy(), 1, 0.1, 3, 1, 0.0,
    )  # fmt: skip
    corners = np.array([[0.0, 0.0], [0.0, 1.0], [1.0, 0.0]])
    case.call(
        "monotonic bounds: midpoint of tiny values",
        corners, np.array([-1.0, 0.0005, 0.9995]), corners.copy(), 1, 1.0, 3, 1, 1e308, [1, 0],
    )  # fmt: skip
    for label, values in (
        ("midpoint of two values: large negative", [-1.7e308, -1e308]),
        ("midpoint of two values: subnormal", [5e-324, 1e-323]),
    ):
        pair = np.array(values)[:, None]
        case.call(label, pair, np.array([0.0, 1.0]), pair.copy(), *single_tree)
    halves = np.r_[np.linspace(-1.5e308, -1e308, 127), np.linspace(1e308, 1.5e308, 129)][:, None]
    case.call(
        "binary search over a NaN threshold",
        halves, np.arange(256.0), np.array([[0.0]]), *single_tree,
    )  # fmt: skip
    with_missing = np.array([[0.0, np.nan], [0.0, 1.0], [0.0, 0.0]])
    case.call(
        "gain of the scan from the right: rounded gradient sums",
        with_missing, np.array([2.0**51, -(2.0**51), 4.0]), with_missing.copy(), *single_tree,
    )  # fmt: skip
    negative_zeros = np.r_[np.arange(-130.0, 0.0), np.full(250, -0.0), np.arange(1.0, 131.0)]
    case.call(
        "thresholds of negative zero",
        negative_zeros[:, None], (negative_zeros > 0).astype(np.float64),
        np.array([[-0.0], [0.0], [-1.0], [1.0]]), *single_tree,
    )  # fmt: skip


def _random_state_case() -> Case:
    case = Case(
        "gbm/regressor/fit_predict_seeded/random_state",
        fit_predict_seeded,
        f"{LIBRARY}. A fit on 200 001 rows with random_state=1 instead of the reference's "
        "0: the seed of the rows the bin thresholds come from follows random_state. The "
        "matrix repeats a block of 1003 values, so that the drawn rows decide the "
        "thresholds.",
    )
    X = np.resize(np.arange(1003.0) * 0.37, (200_001, 1))
    case.call(
        "200 001 rows, random_state 1",
        X, X[:, 0].copy(), np.array([[100.0], [185.0], [300.0]]), 1, 0.1, 2, 1, 0.0, None, 1,
    )  # fmt: skip
    return case


# --------------------------------------------------------------------------------------
# Random sweeps
# --------------------------------------------------------------------------------------
def _sweep_matrix(rng: np.random.Generator, samples: int, features: int) -> np.ndarray:
    """Return a matrix of random feature kinds, with duplicated rows now and then."""
    columns = []
    for _ in range(features):
        kind = int(rng.integers(0, 8))
        if kind <= 2:
            column = rng.normal(scale=float(rng.choice([0.01, 1.0, 1e4])), size=samples)
        elif kind == 3:
            column = np.round(rng.normal(scale=20.0, size=samples), 1) + 0.0
        elif kind == 4:
            column = rng.integers(0, int(rng.choice([2, 7, 24, 300])), size=samples).astype(float)
        elif kind == 5:
            column = np.maximum(np.round(rng.normal(scale=100.0, size=samples)), 0.0)
        elif kind == 6:
            column = np.full(samples, float(rng.normal()))
        else:
            column = rng.exponential(3.0, size=samples)
        if rng.random() < 0.4:
            column = np.where(rng.random(samples) < rng.choice([0.01, 0.1, 0.5]), np.nan, column)
            if np.isnan(column).all():
                column[0] = 0.5
        columns.append(column)
    X = np.column_stack(columns)
    if rng.random() < 0.3:
        X[samples // 2 :] = X[: samples - samples // 2]
    return X


def _sweep_target(rng: np.random.Generator, X: np.ndarray) -> np.ndarray:
    """Return a target of some features, with repeated values now and then."""
    filled = np.nan_to_num(X, nan=-1.0)
    weights = rng.normal(size=X.shape[1])
    scale = np.maximum(np.abs(filled).max(axis=0), 1e-12)
    target = (filled / scale) @ weights + np.sin(3.0 * filled[:, 0] / scale[0])
    target = target + rng.normal(scale=0.3, size=len(X)) + np.isnan(X).sum(axis=1)
    kind = rng.integers(0, 4)
    if kind == 0:
        target = np.round(target, 1) + 0.0
    elif kind == 1:
        target = np.maximum(target, 0.0) * 1000.0  # many zeros, like solar generation
    result: np.ndarray = target * float(rng.choice([1.0, 1.0, 50_000.0, 1e-3]))
    return result


def _sweep_case() -> Case:
    rng = _rng(4)
    gbm = core.GBM_PARAMS
    curve = core.CURVE_PARAMS
    case = Case(
        "gbm/regressor/fit_predict/sweep",
        fit_predict,
        f"{LIBRARY}. Random matrices of 24 to 6000 rows (seed {SEED}, stream 4): features "
        "of a full mantissa on several scales, rounded ones, integers, constants, many "
        "zeros, missing values in 40 % of the columns, repeated rows in 30 % of the "
        "matrices, targets with repeated values. Parameters are random, the GBM_PARAMS of "
        "stage A, or the CURVE_PARAMS of the price curve with a random monotonic "
        "constraint per feature. The rows to predict hold missing values and values "
        "outside the training data.",
    )
    plan: list[tuple[int, int, str]] = [
        (24, 3, "random"), (37, 5, "random"), (64, 4, "curve"), (99, 6, "random"),
        (130, 3, "curve"), (257, 9, "random"), (400, 5, "gbm"), (511, 12, "random"),
        (640, 3, "curve"), (1000, 8, "random"), (1344, 3, "curve"), (1500, 6, "random"),
        (2048, 5, "random"), (2500, 3, "curve"), (3333, 4, "random"), (4096, 3, "random"),
        (6000, 3, "random"),
    ]  # fmt: skip
    for samples, features, parameters in plan:
        X = _sweep_matrix(rng, samples, features)
        y = _sweep_target(rng, X)
        X_predict = _sweep_matrix(rng, 40, features) * 1.5
        X_predict[rng.random(X_predict.shape) < 0.1] = np.nan
        X_predict[:8] = X[:8]
        constraints: Optional[list[int]] = None
        if parameters == "gbm":
            settings = (
                gbm["max_iter"], gbm["learning_rate"], gbm["max_leaf_nodes"],
                gbm["min_samples_leaf"], gbm["l2_regularization"],
            )  # fmt: skip
        elif parameters == "curve":
            settings = (
                curve["max_iter"], curve["learning_rate"], curve["max_leaf_nodes"],
                curve["min_samples_leaf"], curve["l2_regularization"],
            )  # fmt: skip
            constraints = [int(c) for c in rng.integers(-1, 2, size=features)]
        else:
            settings = (
                int(rng.integers(3, 25)),
                float(rng.uniform(0.02, 0.5)),
                int(rng.integers(2, 40)),
                int(rng.integers(1, max(2, samples // 12))),
                float(rng.choice([0.0, 0.0, 1.0, rng.uniform(0.0, 3.0)])),
            )
            if rng.random() < 0.4:
                constraints = [int(c) for c in rng.integers(-1, 2, size=features)]
        case.call(
            f"{samples} rows, {features} features, {parameters} parameters",
            X, y, X_predict, *settings, constraints,
        )  # fmt: skip
    return case


def _subsample_case() -> Case:
    rng = _rng(5)
    case = Case(
        "gbm/regressor/fit_predict/subsample",
        fit_predict,
        f"{LIBRARY}. A fit on 200 400 rows (seed {SEED}, stream 5): the bin thresholds come "
        "from 200 000 rows that numpy's legacy RandomState draws with the seed fit derives "
        "from random_state=0. Matrix and target repeat a block of 1003 rows, so that the "
        "drawn rows decide the thresholds. The gradient sums of that many rows round: "
        "they depend on the order of the samples.",
    )
    block = np.column_stack([rng.normal(size=1003), np.round(rng.normal(size=1003), 1) + 0.0])
    block[rng.random(1003) < 0.05, 0] = np.nan
    X = np.resize(block, (200_400, 2))
    y = np.resize(rng.normal(size=1003) + np.nan_to_num(block[:, 0]), 200_400)
    case.call("200 400 rows", X, y, block[:50], 3, 0.3, 6, 20, 1.0)
    return case


# --------------------------------------------------------------------------------------
# The matrices of the reference
# --------------------------------------------------------------------------------------
class _Recorded:
    """The fits and predictions of the regressors that the reference created."""

    def __init__(self) -> None:
        self.fits: list[tuple[Any, np.ndarray, np.ndarray]] = []
        self.predictions: list[tuple[Any, np.ndarray, np.ndarray]] = []

    def fit_of(self, model: Any) -> tuple[np.ndarray, np.ndarray]:
        """Return the features and targets a model was fitted on."""
        found = [(X, y) for fitted, X, y in self.fits if fitted is model]
        if len(found) != 1:
            raise ValueError(f"expected one fit of the model, found {len(found)}")
        return found[0]

    def predictions_of(self, model: Any) -> tuple[np.ndarray, np.ndarray]:
        """Return all features a model predicted for, and the predictions."""
        found = [(X, out) for used, X, out in self.predictions if used is model]
        if not found:
            raise ValueError("the model predicted nothing")
        return np.concatenate([X for X, _ in found]), np.concatenate([out for _, out in found])


def _matrix(X: Any) -> np.ndarray:
    """Return a data frame as the float64 matrix scikit-learn makes of it."""
    return np.ascontiguousarray(np.asarray(X, dtype=np.float64))


@contextmanager
def _recording() -> Iterator[_Recorded]:
    """Record the arguments of every ``fit`` and ``predict`` of the regressor class."""
    recorded = _Recorded()
    fit, predict = HistGradientBoostingRegressor.fit, HistGradientBoostingRegressor.predict

    def recording_fit(model: Any, X: Any, y: Any) -> Any:
        recorded.fits.append((model, _matrix(X), np.asarray(y, dtype=np.float64).copy()))
        return fit(model, X, y)

    def recording_predict(model: Any, X: Any) -> np.ndarray:
        out: np.ndarray = predict(model, X)
        recorded.predictions.append((model, _matrix(X), out.copy()))
        return out

    with (
        patch.object(HistGradientBoostingRegressor, "fit", recording_fit),
        patch.object(HistGradientBoostingRegressor, "predict", recording_predict),
    ):
        yield recorded


def _check_same(what: str, recorded: np.ndarray, replayed: np.ndarray) -> None:
    """Fail unless the wrapper of a case returned the bits of the reference's own model."""
    if recorded.tobytes() != replayed.tobytes():
        raise ValueError(f"{what}: the recorded function does not reproduce the reference")


def _date(text: str) -> dt.date:
    """Return a date of the market calendar."""
    return to_datetime(text, in_timezone=core.TZ_LOCAL).date()


def _stage_a_inputs() -> core.Inputs:
    """Return synthetic inputs of stage A with the look of the real sources.

    Measurements from 2024-01-01 and weather from 2024-02-24 to 2024-05-12, so that a model
    of May 2024 is fitted on about 1600 hours and the capacity level (95 % quantile of a
    year, at least 60 days) is missing for the first days. Weather values are rounded like
    those of Open-Meteo (one decimal), some hours and single values are missing, and so are
    some measurements before the weather starts.
    """
    rng = _rng(6)
    hours = pd.date_range("2024-01-01", "2024-05-12 23:00", freq="1h", tz="UTC")
    count = len(hours)
    t = np.arange(count)
    day = 2 * np.pi * (t % 24) / 24
    season = 2 * np.pi * t / (24 * 365.25)
    sun = np.maximum(np.sin(day - np.pi / 2), 0.0) * (0.6 - 0.4 * np.cos(season))
    front = np.convolve(rng.normal(size=count + 71), np.ones(72) / 72, mode="valid") * 8.0

    weather: dict[str, np.ndarray] = {}
    for point, _, _ in core.WEATHER_POINTS:
        local = np.convolve(rng.normal(size=count + 11), np.ones(12) / 12, mode="valid") * 3.0
        wind = np.maximum(7.0 + 5.0 * front + 2.0 * local + rng.normal(scale=0.8, size=count), 0.0)
        cloud = np.clip(np.round(50.0 + 60.0 * front + 25.0 * local), 0.0, 100.0)
        weather[f"{point}__wind_speed_100m"] = np.round(wind, 1)
        weather[f"{point}__wind_speed_10m"] = (
            np.round(0.62 * wind + rng.normal(scale=0.3, size=count), 1) + 0.0
        )
        weather[f"{point}__shortwave_radiation"] = np.round(900.0 * sun * (1.0 - 0.007 * cloud))
        weather[f"{point}__temperature_2m"] = (
            np.round(8.0 - 9.0 * np.cos(season) + 4.0 * np.sin(day - 2.0) + local, 1) + 0.0
        )
        weather[f"{point}__cloud_cover"] = cloud
    frame = pd.DataFrame(weather, index=hours)[core.weather_columns()]
    frame = frame[frame.index >= pd.Timestamp("2024-02-24", tz="UTC")]

    mean_wind = (
        frame[[c for c in frame if str(c).endswith("wind_speed_100m")]].mean(axis=1).reindex(hours)
    )
    mean_sun = (
        frame[[c for c in frame if str(c).endswith("shortwave_radiation")]]
        .mean(axis=1)
        .reindex(hours)
    )
    working = (hours.dayofweek < 5).astype(float)
    load = 52_000.0 + 9_000.0 * np.sin(day - 2.2) + 6_000.0 * working - 3_000.0 * np.sin(season)
    load = load + rng.normal(scale=900.0, size=count)
    capacity = 1.0 + 0.1 * t / count  # installed capacity grows
    wind_power = np.minimum((np.nan_to_num(mean_wind, nan=7.0) / 12.0) ** 3, 1.0)
    meas = pd.DataFrame(
        {
            "load_mw": np.round(load * 4.0) / 4.0,
            "wind_on_mw": np.round(
                48_000.0 * capacity * wind_power * rng.uniform(0.9, 1.1, count), 2
            ),
            "wind_off_mw": np.round(7_000.0 * wind_power**0.7 * rng.uniform(0.8, 1.2, count), 2),
            "pv_mw": np.round(
                60.0 * capacity * np.nan_to_num(mean_sun, nan=0.0) * rng.uniform(0.9, 1.1, count), 2
            ),
        },
        index=hours,
    )
    # Gaps of the measurements lie before the weather starts: they reach the capacity level
    # only, and the models of all targets are fitted on the same hours.
    early = np.arange(count) < 1000
    meas.loc[meas.index[early & (rng.random(count) < 0.01)], "load_mw"] = np.nan
    meas.loc[meas.index[900:912], "wind_off_mw"] = np.nan

    leads = {}
    for lead in core.WEATHER_LEADS:
        # A forecast of a longer lead differs more from the analysis.
        noisy = (frame + rng.normal(scale=0.2 * lead, size=frame.shape)).round(1)
        noisy.loc[noisy.index[rng.random(len(noisy)) < 0.01]] = np.nan  # hours without forecast
        values = noisy.to_numpy(copy=True)
        values[rng.random(values.shape) < 0.002] = np.nan  # single missing values
        leads[lead] = pd.DataFrame(values + 0.0, index=noisy.index, columns=noisy.columns)
    price = pd.Series(8.0 + rng.normal(size=count), index=hours)
    return core.Inputs(price=price, meas=meas, weather=leads)


def _stage_a_case() -> Case:
    gbm = core.GBM_PARAMS
    inputs = _stage_a_inputs()
    month = _date("2024-05-01")
    stage_a = core.StageA()
    with _recording() as recorded:
        stage_a.train_month(inputs, month)
        knowledge = core.build_knowledge(inputs, _date("2024-05-06"))
        stage_a.predict(knowledge, month=month)

    case = Case(
        "gbm/regressor/fit_predict_with_level/stage_a",
        fit_predict_with_level,
        f"{LIBRARY}. The feature matrices and targets that StageA.train_month fits its "
        "models on, and the features StageA.predict asks predictions for (issue day "
        "2024-05-06, the hours of D+1 to D+5 and of the load correction), with GBM_PARAMS. "
        f"The inputs are synthetic (seed {SEED}, stream 6): measurements from 2024-01-01, "
        "weather of 12 locations from 2024-02-24 rounded like Open-Meteo's, with missing "
        "hours and values. 66 features: 60 of the weather, hour, weekday, holiday, sine "
        "and cosine of the day of the year, and the capacity level, which is missing for "
        "the first days. The models of load, wind onshore and solar generation (zero at "
        "night) for the weather lead 3: they share the 65 features before the level.",
    )
    for lead, target in ((3, "load_mw"), (3, "wind_on_mw"), (3, "pv_mw")):
        model = stage_a.models[(month, lead, target)]
        X, y = recorded.fit_of(model)
        X_predict, predictions = recorded.predictions_of(model)
        result = case.call(
            f"lead {lead}, {target}: {len(X)} rows",
            X[:, :-1], X[:, -1].copy(), y, X_predict[:, :-1], X_predict[:, -1].copy(),
            gbm["max_iter"], gbm["learning_rate"], gbm["max_leaf_nodes"],
            gbm["min_samples_leaf"], gbm["l2_regularization"],
        )  # fmt: skip
        _check_same(f"stage A {lead} {target}", predictions, result["prediction"])
    return case


def _curve_inputs() -> core.Inputs:
    """Return the inputs of ``tail_inputs`` in ``tests/test_elecpriceresidualload.py``.

    Synthetic hourly history (2024-01-01 .. 2025-06-01): the price rises convexly with the
    residual load.
    """
    index = pd.date_range("2024-01-01", "2025-06-01 23:00", freq="1h", tz="UTC")
    rng = np.random.default_rng(0)
    t = np.arange(len(index))
    resid_gw = (
        38.0
        + 9.0 * np.sin(2 * np.pi * t / (24 * 7))
        + 6.0 * np.sin(2 * np.pi * t / 24)
        + rng.normal(0, 2.0, len(t))
    )
    price = (
        6.0 + 0.2 * np.maximum(resid_gw - 30.0, 0.0) + 0.05 * np.maximum(resid_gw - 45.0, 0.0) ** 2
    )
    price = price + rng.normal(0, 0.5, len(t))
    meas = pd.DataFrame(
        {"load_mw": resid_gw * 1000.0, "wind_on_mw": 0.0, "wind_off_mw": 0.0, "pv_mw": 0.0},
        index=index,
    )
    return core.Inputs(price=pd.Series(price, index=index), meas=meas, weather={})


def _curve_grid(low: float, high: float) -> pd.DataFrame:
    """Return ``_curve_grid`` of the tests: every hour, working day and weekend, 0.5 GW steps."""
    grid = np.arange(low, high + 0.25, 0.5)
    frames = [
        pd.DataFrame({"resid_gw": grid, "hour": hour, "weekend": weekend})
        for hour in range(24)
        for weekend in (0.0, 1.0)
    ]
    return pd.concat(frames, ignore_index=True)


def _curve_case() -> Case:
    curve_params = core.CURVE_PARAMS
    inputs = _curve_inputs()
    # A real history has gaps: the curve of the last week learns from fewer hours.
    gaps = _rng(7).random(len(inputs.price)) < 0.2
    with_gaps = core.Inputs(price=inputs.price[~gaps], meas=inputs.meas, weather={})
    case = Case(
        "gbm/regressor/fit_predict/curve",
        fit_predict,
        f"{LIBRARY}. The feature matrices and prices that PriceCurve.curve fits the price "
        "curve on (CURVE_PARAMS, monotonic_cst=[1, 0, 0]), for the inputs of the fixture "
        "tail_inputs of tests/test_elecpriceresidualload.py (synthetic history, "
        "numpy.random.default_rng(0)) and three weeks, the last one with 20 % of the "
        f"prices missing (seed {SEED}, stream 7). Features: residual load in GW, hour, "
        "weekend. Predictions for the grid of the tests, 20 to 70 GW in every hour.",
    )
    grid = _curve_grid(20.0, 70.0)
    for label, source, day in (
        ("week of 2025-06-02", inputs, "2025-06-02"),
        ("week of 2024-03-25", inputs, "2024-03-31"),
        ("week of 2024-10-21, prices missing", with_gaps, "2024-10-27"),
    ):
        with _recording() as recorded:
            model = core.PriceCurve().curve(source, _date(day))
            tree = model.tree if isinstance(model, core.TailCurve) else model
            tree.predict(grid)
        X, y = recorded.fit_of(tree)
        X_predict, predictions = recorded.predictions_of(tree)
        result = case.call(
            f"{label}: {len(X)} rows",
            X, y, X_predict,
            curve_params["max_iter"], curve_params["learning_rate"],
            curve_params["max_leaf_nodes"], curve_params["min_samples_leaf"],
            curve_params["l2_regularization"], [1, 0, 0],
        )  # fmt: skip
        _check_same(f"price curve {label}", predictions, result["prediction"])
    return case


def record() -> list[Case]:
    """Record the cases of the gradient boosting.

    Raises:
        RuntimeError: If another scikit-learn than the one of the reference is installed.
    """
    if sklearn.__version__ != SKLEARN_VERSION:
        raise RuntimeError(
            f"scikit-learn {sklearn.__version__} is installed, the cases need {SKLEARN_VERSION}"
        )
    return [
        *_threshold_cases(),
        _bin_mapper_case(),
        _bin_mapper_transform_case(),
        *_random_cases(),
        _branch_case(),
        _sweep_case(),
        _subsample_case(),
        _random_state_case(),
        _stage_a_case(),
        _curve_case(),
    ]
