"""Golden cases of the scipy functions the reference calls.

``rust/crates/eos-scipy`` ports three functions of scipy 1.17.1, as the reference uses them:

- ``scipy.linalg.expm`` (``thermal/thermallearning.py:rc2_transition``,
  ``thermal/thermaldistribution.py:build_distribution_dynamics`` and ``step_distribution``),
  with the BLAS and LAPACK routines of OpenBLAS it calls (``scipy/openblas``),
- ``scipy.optimize.least_squares`` (``thermal/thermallearning.py:fit_room_model``),
- ``scipy.interpolate.RegularGridInterpolator`` and the module
  ``akkudoktoreos.utils.gridinterpolator`` built on it.

Each group first records what the reference itself passes to scipy (captured while its own
functions run), then direct calls for every branch, then random sweeps. Random numbers come
from ``np.random.default_rng([SEED, stream])`` and use all bits of a double.

OpenBLAS runs in one thread (the recorder pins ``OPENBLAS_NUM_THREADS=1``). With several
threads ``expm`` of scipy itself gives other last bits from 12 x 12 on.
"""

import io
import math
import os
import pickle  # noqa: S403 - pickles of the reference's own table and of objects made here
import pickletools
import warnings
from collections.abc import Callable, Iterator
from contextlib import contextmanager, suppress
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Literal, Optional, cast
from unittest.mock import patch

import numpy as np
import scipy
import scipy.linalg
import scipy.optimize
from scipy.interpolate import NearestNDInterpolator, RegularGridInterpolator
from scipy.linalg import blas, lapack
from scipy.linalg._matfuncs_expm import pade_UV_calc as _pade_uv_calc
from scipy.linalg._matfuncs_expm import pick_pade_structure as _pick_pade_structure
from scipy.optimize._lsq import common as _lsq_common
from scipy.optimize._lsq import trf as _lsq_trf

from akkudoktoreos.prediction import interpolator as selfconsumption
from akkudoktoreos.thermal import thermaldistribution, thermallearning
from akkudoktoreos.utils import gridinterpolator
from akkudoktoreos.utils.datetimeutil import to_datetime, to_duration
from akkudoktoreos.thermal.thermalmodels import (
    ThermalBuildingRC2Parameters,
    ThermalRC2Parameters,
)
from parity.case import Case

SEED = 20261218
SCIPY_VERSION = "1.17.1"

# The largest matrix the port of the OpenBLAS routines takes (``openblas::MAX_ORDER``).
MAX_ORDER = 32


def _rng(stream: int) -> np.random.Generator:
    """Return the generator of one group of cases."""
    return np.random.default_rng([SEED, stream])


# --------------------------------------------------------------------------------------
# OpenBLAS: the recorded functions
# --------------------------------------------------------------------------------------
def dgemm(
    alpha: list[float],
    a: list[np.ndarray],
    b: list[np.ndarray],
    beta: list[float],
    c: list[np.ndarray],
) -> list[np.ndarray]:
    """Return ``alpha * a @ b + beta * c`` of ``dgemm`` of scipy's OpenBLAS for each element.

    The matrices are passed to Fortran in column-major order, as LAPACK code does.
    """
    return [
        np.ascontiguousarray(
            blas.dgemm(
                one_alpha,
                np.asfortranarray(one_a),
                np.asfortranarray(one_b),
                beta=one_beta,
                c=np.asfortranarray(one_c),
            )
        )
        for one_alpha, one_a, one_b, one_beta, one_c in zip(alpha, a, b, beta, c, strict=True)
    ]


def matmul(x: list[np.ndarray], y: list[np.ndarray]) -> list[np.ndarray]:
    """Return ``x @ y`` of numpy for each pair of C ordered matrices (numpy's OpenBLAS)."""
    return [np.matmul(one_x, one_y) for one_x, one_y in zip(x, y, strict=True)]


def dgemv(
    alpha: list[float], a: list[np.ndarray], x: list[np.ndarray], y: list[np.ndarray]
) -> list[np.ndarray]:
    """Return ``alpha * a @ x + y`` of ``dgemv`` of scipy's OpenBLAS for each element."""
    return [
        blas.dgemv(one_alpha, np.asfortranarray(one_a), one_x, beta=1.0, y=one_y)
        for one_alpha, one_a, one_x, one_y in zip(alpha, a, x, y, strict=True)
    ]


def dgemv_strided(
    alpha: list[float], a: list[np.ndarray], x: list[np.ndarray], y: list[np.ndarray]
) -> list[np.ndarray]:
    """Return ``dgemv`` like :func:`dgemv`, with ``x`` passed with an increment of two."""
    results = []
    for one_alpha, one_a, one_x, one_y in zip(alpha, a, x, y, strict=True):
        spread = np.zeros(2 * one_x.size)
        spread[::2] = one_x
        results.append(
            blas.dgemv(one_alpha, np.asfortranarray(one_a), spread, beta=1.0, y=one_y, incx=2)
        )
    return results


def dgetrf(a: list[np.ndarray]) -> dict[str, list[Any]]:
    """Return the LU factorization of ``dgetrf`` of scipy's OpenBLAS for each matrix.

    Returns:
        ``lu``: the factors in one matrix; ``piv``: the row each row was exchanged with
        (from 0, as scipy returns it); ``info``: 0 or the number of the first column with a
        zero pivot.
    """
    lu, piv, info = [], [], []
    for matrix in a:
        one_lu, one_piv, one_info = lapack.dgetrf(np.asfortranarray(matrix))
        lu.append(np.ascontiguousarray(one_lu))
        piv.append(one_piv.astype(np.int64))
        info.append(int(one_info))
    return {"lu": lu, "piv": piv, "info": info}


def dgetrs(lu: list[np.ndarray], piv: list[np.ndarray], b: list[np.ndarray]) -> list[np.ndarray]:
    """Return the solution of ``A^T X = B`` of ``dgetrs('T')`` for each element.

    Args:
        lu: The factors of ``dgetrf``.
        piv: The row exchanges of ``dgetrf``, from 0.
        b: The right hand sides, as columns.
    """
    solutions = []
    for one_lu, one_piv, one_b in zip(lu, piv, b, strict=True):
        solution, info = lapack.dgetrs(
            np.asfortranarray(one_lu), one_piv.astype(np.int32), np.asfortranarray(one_b), trans=1
        )
        if info != 0:
            raise ValueError(f"dgetrs returned info {info}")
        solutions.append(np.ascontiguousarray(solution))
    return solutions


def ddot(x: list[np.ndarray], y: list[np.ndarray]) -> list[float]:
    """Return ``np.dot(x, y)`` of each pair of vectors (``ddot`` of numpy's OpenBLAS)."""
    return [float(np.dot(one_x, one_y)) for one_x, one_y in zip(x, y, strict=True)]


def dnrm2(x: list[np.ndarray]) -> list[float]:
    """Return ``dnrm2`` of scipy's OpenBLAS for each vector."""
    return [float(blas.dnrm2(one)) for one in x]


def dgemv_t(
    alpha: list[float], a: list[np.ndarray], x: list[np.ndarray], y: list[np.ndarray]
) -> list[np.ndarray]:
    """Return ``alpha * a.T @ x + y`` of ``dgemv('T')`` of scipy's OpenBLAS for each element."""
    return [
        blas.dgemv(one_alpha, np.asfortranarray(one_a), one_x, beta=1.0, y=one_y, trans=1)
        for one_alpha, one_a, one_x, one_y in zip(alpha, a, x, y, strict=True)
    ]


def dger(
    alpha: list[float], x: list[np.ndarray], y: list[np.ndarray], a: list[np.ndarray]
) -> list[np.ndarray]:
    """Return ``a + alpha * outer(x, y)`` of ``dger`` of scipy's OpenBLAS for each element."""
    return [
        np.ascontiguousarray(blas.dger(one_alpha, one_x, one_y, a=np.asfortranarray(one_a)))
        for one_alpha, one_x, one_y, one_a in zip(alpha, x, y, a, strict=True)
    ]


def drot(
    x: list[np.ndarray], y: list[np.ndarray], c: list[float], s: list[float]
) -> dict[str, list[np.ndarray]]:
    """Return the two rotated vectors of ``drot`` of scipy's OpenBLAS for each element."""
    rotated = [
        blas.drot(one_x, one_y, one_c, one_s)
        for one_x, one_y, one_c, one_s in zip(x, y, c, s, strict=True)
    ]
    return {"x": [pair[0] for pair in rotated], "y": [pair[1] for pair in rotated]}


def dot_matrix_vector(a: list[np.ndarray], x: list[np.ndarray]) -> dict[str, list[np.ndarray]]:
    """Return ``a.dot(x)`` and ``a.T.dot(y)`` of numpy for each C ordered matrix.

    ``x`` holds one vector of the columns' length followed by one of the rows' length.
    """
    columns = [one_a.shape[1] for one_a in a]
    return {
        "a.dot(x)": [
            one_a.dot(one_x[:count]) for one_a, one_x, count in zip(a, x, columns, strict=True)
        ],
        "a.T.dot(y)": [
            one_a.T.dot(one_x[count:]) for one_a, one_x, count in zip(a, x, columns, strict=True)
        ],
    }


def svd(a: np.ndarray) -> dict[str, np.ndarray]:
    """Return ``scipy.linalg.svd(a, full_matrices=False)``."""
    u, s, vh = scipy.linalg.svd(a, full_matrices=False)
    return {"u": np.ascontiguousarray(u), "s": s, "vh": np.ascontiguousarray(vh)}


def svd_each(a: list[np.ndarray]) -> dict[str, list[np.ndarray]]:
    """Return ``scipy.linalg.svd(a, full_matrices=False)`` of each matrix."""
    results = [svd(one) for one in a]
    return {key: [result[key] for result in results] for key in ("u", "s", "vh")}


# --------------------------------------------------------------------------------------
# OpenBLAS: the cases
# --------------------------------------------------------------------------------------
def _matrix(rng: np.random.Generator, rows: int, columns: int) -> np.ndarray:
    """Return a matrix of standard normal numbers."""
    return rng.standard_normal((rows, columns))


def _openblas_cases() -> list[Case]:
    """Return the cases of the BLAS and LAPACK routines."""
    rng = _rng(1)
    sizes = range(1, MAX_ORDER + 1)

    gemm = Case(
        "scipy/openblas/dgemm",
        dgemm,
        "dgemm of scipy's OpenBLAS 0.3.30 (Haswell kernel), one product per element. Square "
        f"matrices of 1 to 17, 20, 24, 25, 31 and {MAX_ORDER} rows with beta 0 (over a C of "
        "NaN), 1 and 60, as expm calls it, then other alpha and beta, then rectangular "
        "shapes, then tall ones of up to 1030 rows, as dgesdd calls it. Standard normal "
        f"numbers of default_rng([{SEED}, 1]).",
    )
    alpha, a, b, beta, c = [], [], [], [], []
    for n in (*range(1, 18), 20, 24, 25, 31, 32):
        for one_beta in (0.0, 1.0, 60.0):
            alpha.append(1.0)
            a.append(_matrix(rng, n, n))
            b.append(_matrix(rng, n, n))
            beta.append(one_beta)
            c.append(np.full((n, n), np.nan) if one_beta == 0.0 else _matrix(rng, n, n))
    gemm.sweep("square", ("alpha", "a", "b", "beta", "c"), alpha, a, b, beta, c)
    alpha, a, b, beta, c = [], [], [], [], []
    for n in (1, 2, 3, 4, 5, 7, 8, 9, 13, 16):
        for one_alpha, one_beta in ((-1.0, 1.0), (0.7, -0.3), (0.0, 0.5), (2.5, 0.0)):
            alpha.append(one_alpha)
            a.append(_matrix(rng, n, n))
            b.append(_matrix(rng, n, n))
            beta.append(one_beta)
            c.append(_matrix(rng, n, n))
    gemm.sweep("other alpha and beta", ("alpha", "a", "b", "beta", "c"), alpha, a, b, beta, c)
    alpha, a, b, beta, c = [], [], [], [], []
    for _ in range(40):
        m, n, k = (int(value) for value in rng.integers(1, MAX_ORDER + 1, size=3))
        alpha.append(1.0)
        a.append(_matrix(rng, m, k))
        b.append(_matrix(rng, k, n))
        beta.append(1.0)
        c.append(_matrix(rng, m, n))
    gemm.sweep("rectangular", ("alpha", "a", "b", "beta", "c"), alpha, a, b, beta, c)
    alpha, a, b, beta, c = [], [], [], [], []
    for m, n in (
        (33, 1),
        (40, 2),
        (67, 4),
        (101, 3),
        (130, 4),
        (255, 5),
        (300, 3),
        (513, 4),
        (600, 2),
        (1030, 4),
    ):
        alpha.append(1.0)
        a.append(_matrix(rng, m, n))
        b.append(_matrix(rng, n, n))
        beta.append(0.0)
        c.append(np.full((m, n), np.nan))
    gemm.sweep("tall", ("alpha", "a", "b", "beta", "c"), alpha, a, b, beta, c)

    numpy_matmul = Case(
        "scipy/openblas/matmul",
        matmul,
        "x @ y of numpy for C ordered matrices (cblas_dgemm of numpy's OpenBLAS 0.3.31): the "
        f"squarings of expm (x @ x, 2 to 17, 20, 24, 25, 31 and {MAX_ORDER} rows) and other "
        "products. Standard "
        f"normal numbers of default_rng([{SEED}, 1]).",
    )
    squares = [_matrix(rng, n, n) for n in (*range(2, 18), 20, 24, 25, 31, 32)]
    numpy_matmul.sweep("x @ x", ("x", "y"), squares, squares)
    x, y = [], []
    for _ in range(25):
        m, n, k = (int(value) for value in rng.integers(2, MAX_ORDER + 1, size=3))
        x.append(_matrix(rng, m, k))
        y.append(_matrix(rng, k, n))
    numpy_matmul.sweep("x @ y", ("x", "y"), x, y)

    gemv = Case(
        "scipy/openblas/dgemv",
        dgemv,
        "dgemv('N') of scipy's OpenBLAS 0.3.30 with beta 1 (the kernel adds to y), one "
        f"product per element: 4 to {MAX_ORDER} rows with 1 to 12 columns, 1 to 3 rows with 1 "
        "to 3 columns, and square matrices up to 32, with alpha 1 (expm) and, up to 12 rows and "
        "for the square ones, -1 (dgetrf) and 0.7; then alpha 0 and -0 over a matrix with NaN "
        "or an infinity (OpenBLAS returns y as it is; first the call dgemv(0, [[inf]], [1], "
        "y=[1])), and matrices of 2048 to 4100 rows (the kernel works in blocks of 2048 "
        "rows; first 2048 x 1 ones times [1]). Standard normal "
        f"numbers of default_rng([{SEED}, 1]), and of default_rng([{SEED}, 24]) for the last "
        "two sweeps.",
    )
    alpha, a, x, y = [], [], [], []
    # With 1 to 3 rows and 4 columns or more the kernel runs a loop nothing here reaches.
    shapes = [(m, n) for m in sizes for n in range(1, 13) if m >= 4 or n <= 3]
    shapes += [(n, n) for n in range(13, 33)]
    for m, n in shapes:
        for one_alpha in (1.0, -1.0, 0.7) if m <= 12 or m == n else (1.0,):
            alpha.append(one_alpha)
            a.append(_matrix(rng, m, n))
            x.append(rng.standard_normal(n))
            y.append(rng.standard_normal(m))
    gemv.sweep("all shapes", ("alpha", "a", "x", "y"), alpha, a, x, y)
    alpha, a, x, y = [], [], [], []
    shapes = [(m, n) for m in (1, 2, 3) for n in range(4, 14)]
    shapes += [(int(m), int(n)) for m, n in zip(rng.integers(33, 80, 20), rng.integers(1, 26, 20))]
    for m, n in shapes:
        alpha.append(1.0)
        a.append(_matrix(rng, m, n))
        x.append(rng.standard_normal(n))
        y.append(rng.standard_normal(m))
    gemv.sweep("narrow and tall", ("alpha", "a", "x", "y"), alpha, a, x, y)
    alpha, a, x, y = [], [], [], []
    for m, n in [(m, n) for m in range(1, 14) for n in range(1, 10)]:
        alpha.append(1.0)
        a.append(_matrix(rng, m, n))
        x.append(rng.standard_normal(n))
        y.append(rng.standard_normal(m))
    gemv_strided = Case(
        "scipy/openblas/dgemv_strided",
        dgemv_strided,
        "dgemv('N') of scipy's OpenBLAS 0.3.30 with x passed with an increment of two, as "
        "dlarf applies a reflector from the right: the kernel then takes the last one to "
        "three columns one by one. 1 to 13 rows with 1 to 9 columns, then alpha 0 and -0 over "
        "a matrix with NaN or an infinity, and a matrix of 2054 rows. Standard normal numbers "
        f"of default_rng([{SEED}, 1]), and of default_rng([{SEED}, 24]) for the last two "
        "sweeps.",
    )
    gemv_strided.sweep("all shapes", ("alpha", "a", "x", "y"), alpha, a, x, y)

    getrf = Case(
        "scipy/openblas/dgetrf",
        dgetrf,
        "dgetrf of scipy's OpenBLAS 0.3.30 (its own getf2, up to 33 columns), one "
        f"factorization per element: random matrices of 1 to {MAX_ORDER} rows, then matrices "
        "with a zero pivot, a zero column, equal rows, pivots of equal size, a pivot below "
        "the smallest normal number, and an infinite pivot, then matrices with NaN (the "
        "matrix [[1, 0, 0], [NaN, 1, 0], [3, 0, 1]], whose pivots are the rows 1, 1, 2; "
        f"for 1 to {MAX_ORDER} rows a first column of 1 to n with NaN in the first, the second "
        "or the last row, and random matrices with one to three NaN, a third of them of "
        "whole numbers with an infinity): idamax of OpenBLAS keeps or drops a NaN by its "
        "place, and from nine elements on by whether the column starts on a multiple of 16 "
        "bytes; scipy passes a matrix that does. Standard normal "
        f"numbers of default_rng([{SEED}, 1]), and of default_rng([{SEED}, 25]) for NaN.",
    )
    matrices = [_matrix(rng, n, n) for n in sizes for _ in range(3)]
    factors = getrf.sweep("random", ("a",), matrices)
    getrf.sweep("special", ("a",), _special_lu_matrices(rng))
    getrf.sweep("NaN", ("a",), _nan_lu_matrices(_rng(25)))

    getrs = Case(
        "scipy/openblas/dgetrs",
        dgetrs,
        "dgetrs('T') of scipy's OpenBLAS 0.3.30 in one thread on factors of the dgetrf "
        f"case (one of each size): as many right hand sides as rows (2 to {MAX_ORDER}, as expm "
        "calls it), then "
        "other numbers of right hand sides from 2 on. Standard normal numbers of "
        f"default_rng([{SEED}, 1]).",
    )
    lu, piv, rhs = [], [], []
    for one_lu, one_piv in zip(factors["lu"][1::3], factors["piv"][1::3], strict=True):
        n = one_lu.shape[0]
        if n >= 2:
            lu.append(one_lu)
            piv.append(one_piv)
            rhs.append(_matrix(rng, n, n))
    getrs.sweep("square", ("lu", "piv", "b"), lu, piv, rhs)
    lu, piv, rhs = [], [], []
    for one_lu, one_piv in zip(factors["lu"][::3], factors["piv"][::3], strict=True):
        n = one_lu.shape[0]
        if n >= 2:
            lu.append(one_lu)
            piv.append(one_piv)
            rhs.append(_matrix(rng, n, int(rng.integers(2, 41))))
    getrs.sweep("other numbers of right hand sides", ("lu", "piv", "b"), lu, piv, rhs)

    dot = Case(
        "scipy/openblas/ddot",
        ddot,
        "np.dot of two vectors (ddot of numpy's OpenBLAS 0.3.31), one product per element: "
        f"0 to 70 elements. Standard normal numbers of default_rng([{SEED}, 1]).",
    )
    lengths = [n for n in range(71) for _ in range(2)]
    dot.sweep(
        "all lengths",
        ("x", "y"),
        [rng.standard_normal(n) for n in lengths],
        [rng.standard_normal(n) for n in lengths],
    )
    extra = _rng(24)
    alpha, a, x, y = [0.0], [np.array([[np.inf]])], [np.array([1.0])], [np.array([1.0])]
    for m, n in ((1, 1), (3, 2), (4, 4), (9, 5)):
        for value in (np.inf, np.nan):
            for zero in (0.0, -0.0):
                matrix = _matrix(extra, m, n)
                matrix[m // 2, n // 2] = value
                alpha.append(zero)
                a.append(matrix)
                x.append(extra.standard_normal(n))
                y.append(extra.standard_normal(m))
    gemv.sweep("alpha of zero over NaN and infinity", ("alpha", "a", "x", "y"), alpha, a, x, y)
    gemv_strided.sweep(
        "alpha of zero over NaN and infinity", ("alpha", "a", "x", "y"), alpha, a, x, y
    )
    alpha, a, x, y = [1.0], [np.ones((2048, 1))], [np.array([1.0])], [np.zeros(2048)]
    for m, n in ((2048, 2), (2051, 3), (4097, 1), (4100, 6)):
        alpha.append(-1.0 if n == 3 else 1.0)
        a.append(_matrix(extra, m, n))
        x.append(extra.standard_normal(n))
        y.append(extra.standard_normal(m))
    gemv.sweep("2048 rows and more", ("alpha", "a", "x", "y"), alpha, a, x, y)
    gemv_strided.sweep(
        "2048 rows and more",
        ("alpha", "a", "x", "y"),
        [1.0],
        [_matrix(extra, 2054, 7)],
        [extra.standard_normal(7)],
        [extra.standard_normal(2054)],
    )
    return [gemm, numpy_matmul, gemv, gemv_strided, getrf, getrs, dot]


def _in_sums(*sums: list[float]) -> np.ndarray:
    """Return a vector of 16 values that the kernel of ``dnrm2`` adds to its four sums."""
    x = np.zeros(16)
    for lane, values in enumerate(sums):
        x[lane : lane + 4 * len(values) : 4] = values
    return x


def _x87_rounding_vectors() -> list[np.ndarray]:
    """Return vectors whose sums of squares round in the rare ways of the x87 unit.

    The squares of the integers add up to a chosen integer without rounding. A sum of
    ``2**64 - 1`` plus more than one half carries into the next power of two. A sum of
    ``2**63 + 1`` that is added to one of ``2**64`` times its size lies above the middle
    of two numbers of 64 bits only by its last bit: the vectors of the third sum were
    searched among 200 000 random ones, where rounding that tie to even gives another
    double. ``2**64 - 2`` and ``2**64 + 4`` are one less than a square after the shift of
    the root, ``2**64 - 1`` and ``2**64 + 2`` the product of two neighbours.
    """
    ones = [4294967295.0, 92681.0, 370.0, 173.0]  # squares add up to 2**64 - 1
    below = [4294967295.0, 92680.0, 530.0, 267.0]  # squares add up to 2**64 - 2
    half = [3037000499.0, 76996.0, 374.0, 54.0]  # squares add up to 2**63 + 1
    for values, total in ((ones, 2**64 - 1), (below, 2**64 - 2), (half, 2**63 + 1)):
        if sum(int(value) ** 2 for value in values) != total:
            raise RuntimeError(f"the squares of {values} do not add up to {total}")
    vectors = [
        _in_sums(ones, [0.75]),
        _in_sums(ones, [0.5, 0.5]),
        _in_sums(ones, [0.5]),
        _in_sums(ones),
        _in_sums(below),
        _in_sums([4294967296.0, 2.0]),
        _in_sums(half, [], half),
        np.array([1e308, 1e308]),
        np.full(9, 5.5e307),
    ]
    for third in (
        ("0x1.445428fd0a276p+63", "0x1.1269df5d3f7f4p+63"),
        ("0x1.26998ba146fcep+63", "0x1.f517863b994a6p+62", "0x1.db52dcbfd1dc4p+62"),
        ("0x1.e528be67c6952p+62", "0x1.a647e074f2576p+62", "0x1.0372dbd648d8fp+63"),
        ("0x1.4c2dc1a2153a2p+63", "0x1.0ef3933233b8ep+63"),
        ("0x1.e8426a3696d0ep+62", "0x1.1cb449b43fb8cp+63", "0x1.a9b49355ae808p+62"),
        ("0x1.0cd3dbec928e8p+63", "0x1.230c057bcc7a6p+63", "0x1.a8a0f69831b0fp+62"),
    ):
        vectors.append(_in_sums(half, [], [float.fromhex(value) for value in third]))
    return vectors


def _svd_kernel_cases() -> list[Case]:
    """Return the cases of the BLAS routines that only the singular values reach."""
    rng = _rng(10)

    nrm2 = Case(
        "scipy/openblas/dnrm2",
        dnrm2,
        "dnrm2 of scipy's OpenBLAS 0.3.30 (the x87 kernel: 64 bits of mantissa, rounded "
        "twice), one norm per element: 1 to 40 standard normal numbers, then vectors whose "
        "squares would overflow or underflow a double, subnormal numbers, zeros, numbers "
        "of very different size, and vectors of 16 values whose sums of 64 bits carry or lie "
        f"next to the middle of two numbers. default_rng([{SEED}, 10]).",
    )
    lengths = [n for n in range(1, 41) for _ in range(4)]
    nrm2.sweep("all lengths", ("x",), [rng.standard_normal(n) for n in lengths])
    special = []
    for n in (2, 3, 7, 8, 9, 17):
        special += [
            rng.standard_normal(n) * 1e200,
            rng.standard_normal(n) * 1e-200,
            rng.standard_normal(n) * 5e-324 * 1e6,
            rng.standard_normal(n) * 1e-162,
            np.full(n, 1.7976931348623157e308),
            np.zeros(n),
            np.exp(rng.uniform(-300.0, 300.0, n)),
            np.where(np.arange(n) == n // 2, rng.standard_normal(n), 0.0),
            rng.standard_normal(n) * np.exp2(rng.integers(-40, 40, n).astype(float)),
        ]
    nrm2.sweep("extreme sizes", ("x",), special)
    nrm2.sweep("the rounding of the sums of 64 bits", ("x",), _x87_rounding_vectors())

    gemv_t = Case(
        "scipy/openblas/dgemv_t",
        dgemv_t,
        "dgemv('T') of scipy's OpenBLAS 0.3.30 with beta 1 (the kernel adds to y), one "
        "product per element: 1 to 21 rows with 1 to 9 columns, taller matrices up to 70 "
        "rows, and two of more than 2048 rows (two blocks of the kernel), with alpha 1, as "
        "dlarf calls it, and 0.7; then alpha 0 and -0 over a matrix with NaN or an infinity "
        "(OpenBLAS returns y as it is). Standard normal numbers of "
        f"default_rng([{SEED}, 10]), and of default_rng([{SEED}, 26]) for the last sweep.",
    )
    alpha, a, x, y = [], [], [], []
    shapes = [(m, n) for m in range(1, 22) for n in range(1, 10)]
    shapes += [(int(m), int(n)) for m, n in zip(rng.integers(22, 71, 40), rng.integers(1, 10, 40))]
    shapes += [(2049, 3), (2055, 7)]
    for index, (m, n) in enumerate(shapes):
        alpha.append(0.7 if index % 3 == 2 else 1.0)
        a.append(_matrix(rng, m, n))
        x.append(rng.standard_normal(m))
        y.append(rng.standard_normal(n))
    gemv_t.sweep("all shapes", ("alpha", "a", "x", "y"), alpha, a, x, y)
    extra = _rng(26)
    alpha, a, x, y = [0.0], [np.array([[np.inf]])], [np.array([1.0])], [np.array([1.0])]
    for m, n in ((1, 1), (3, 2), (4, 4), (9, 5)):
        for value in (np.inf, np.nan):
            for zero in (0.0, -0.0):
                matrix = _matrix(extra, m, n)
                matrix[m // 2, n // 2] = value
                alpha.append(zero)
                a.append(matrix)
                x.append(extra.standard_normal(m))
                y.append(extra.standard_normal(n))
    gemv_t.sweep("alpha of zero over NaN and infinity", ("alpha", "a", "x", "y"), alpha, a, x, y)

    ger = Case(
        "scipy/openblas/dger",
        dger,
        "dger of scipy's OpenBLAS 0.3.30 (its daxpy kernel fuses the first rows up to a "
        "multiple of 16), one update per element: 1 to 40 rows with 1 to 5 columns. Standard "
        f"normal numbers of default_rng([{SEED}, 10]).",
    )
    alpha, x, y, a = [], [], [], []
    for m in range(1, 41):
        for n in (1, 2, 5):
            alpha.append(float(rng.standard_normal()))
            x.append(rng.standard_normal(m))
            y.append(rng.standard_normal(n))
            a.append(_matrix(rng, m, n))
    ger.sweep("all shapes", ("alpha", "x", "y", "a"), alpha, x, y, a)

    rot = Case(
        "scipy/openblas/drot",
        drot,
        "drot of scipy's OpenBLAS 0.3.30 (fused in its vector code and in its loops), one "
        "rotation per element: 1 to 40 values, with a rotation of unit length and with any "
        f"c and s. Standard normal numbers of default_rng([{SEED}, 10]).",
    )
    x, y, c, s = [], [], [], []
    for n in range(1, 41):
        for unit in (True, False):
            angle = float(rng.uniform(0.0, 2.0 * np.pi))
            x.append(rng.standard_normal(n))
            y.append(rng.standard_normal(n))
            c.append(float(np.cos(angle)) if unit else float(rng.standard_normal()))
            s.append(float(np.sin(angle)) if unit else float(rng.standard_normal()))
    rot.sweep("all lengths", ("x", "y", "c", "s"), x, y, c, s)

    matrix_vector = Case(
        "scipy/openblas/dot_matrix_vector",
        dot_matrix_vector,
        "a.dot(x) and a.T.dot(y) of numpy for a C ordered matrix (cblas_dgemv of numpy's "
        "OpenBLAS 0.3.31: dgemv('T') and dgemv('N') on the transposed memory), as "
        "least_squares multiplies with the Jacobian and the singular vectors: 1 to 30 rows "
        "with 1 to 9 columns, and taller matrices. x holds the vector for a.dot followed by "
        f"the one for a.T.dot. Standard normal numbers of default_rng([{SEED}, 10]).",
    )
    shapes = [(m, n) for m in range(1, 31) for n in range(1, 10)]
    shapes += [(int(m), int(n)) for m, n in zip(rng.integers(31, 400, 12), rng.integers(1, 10, 12))]
    matrix_vector.sweep(
        "all shapes",
        ("a", "x"),
        [_matrix(rng, m, n) for m, n in shapes],
        [rng.standard_normal(m + n) for m, n in shapes],
    )
    return [nrm2, gemv_t, ger, rot, matrix_vector]


def _svd_matrices(rng: np.random.Generator) -> list[np.ndarray]:
    """Return matrices for the branches of ``dgesdd`` and of the QR iteration of ``dbdsqr``."""
    matrices = []
    for rows, columns in ((2, 2), (3, 3), (5, 4), (6, 6), (9, 4), (12, 7), (30, 5), (40, 25)):
        base = _matrix(rng, rows, columns)
        graded = base * np.exp(-3.0 * np.arange(columns))
        steep = base * np.exp(-12.0 * np.arange(columns))
        reverse = base * np.exp(-9.0 * np.arange(columns)[::-1])
        zero_column = base.copy()
        zero_column[:, columns // 2] = 0.0
        equal_columns = base.copy()
        equal_columns[:, columns - 1] = equal_columns[:, 0]
        low_rank = np.outer(rng.standard_normal(rows), rng.standard_normal(columns))
        diagonal = np.zeros((rows, columns))
        diagonal[np.arange(columns), np.arange(columns)] = rng.standard_normal(columns)
        bidiagonal = np.triu(np.tril(base, 1))
        orthogonal = np.linalg.qr(_matrix(rng, rows, columns))[0]
        matrices += [
            graded,
            steep,
            reverse,
            zero_column,
            equal_columns,
            low_rank,
            diagonal,
            bidiagonal,
            orthogonal,
            np.zeros((rows, columns)),
            np.eye(rows, columns),
            np.ones((rows, columns)),
            base * 1e-150,
            base * 1e150,
            base * 1e-300,
            base * 1e300,
            graded * 1e-290,
        ]
    return matrices


def _bidiagonal(d: np.ndarray, e: np.ndarray) -> np.ndarray:
    """Return the upper bidiagonal matrix of a diagonal and the one above it.

    ``dgesdd`` reduces such a matrix with reflectors that are the identity, so the QR
    iteration starts from these very numbers.
    """
    n = len(d)
    a = np.zeros((n, n))
    a[np.arange(n), np.arange(n)] = d
    a[np.arange(n - 1), np.arange(1, n)] = e
    return a


def _svd_tie_matrices(rng: np.random.Generator) -> list[np.ndarray]:
    """Return bidiagonal matrices of a few small numbers and with zeros on the diagonal.

    Equal magnitudes are the ties of the comparisons of ``dbdsqr``, ``dlas2`` and
    ``dlasv2``; a zero on the diagonal is a rotation of ``dlartg`` with ``f = 0``.
    """
    numbers = np.array([1.0, -1.0, 2.0, -2.0, 0.5, 3.0, 0.0, 4.0])
    matrices = []
    for n in (2, 3, 4, 5, 6, 8):
        for _ in range(20):
            matrices.append(_bidiagonal(rng.choice(numbers, n), rng.choice(numbers, n - 1)))
    for n in (2, 3, 4, 5, 7):
        for where in range(n):
            d = rng.standard_normal(n)
            d[where] = 0.0
            matrices.append(_bidiagonal(d, rng.standard_normal(n - 1)))
        matrices.append(_bidiagonal(np.zeros(n), rng.standard_normal(n - 1)))
    return matrices


def _svd_graded_matrices(rng: np.random.Generator) -> list[np.ndarray]:
    """Return matrices whose numbers differ by hundreds of orders of magnitude.

    A column or a row near the smallest double (the scaled branch of ``dlarfg``: the
    matrix as a whole is not small, so ``dgesdd`` does not scale it), bidiagonal matrices
    graded in both directions with small and large numbers above the diagonal (the scaled
    branch of ``dlartg``), full matrices with graded rows and columns, and bidiagonal
    matrices with nearly equal numbers or one tiny number.
    """
    matrices = []
    for rows, columns in ((2, 2), (3, 3), (5, 4), (7, 7), (12, 5), (30, 6)):
        for scale in (1e-300, 3e-316):
            for where in (0, columns // 2, columns - 1):
                a = _matrix(rng, rows, columns)
                a[:, where] *= scale
                matrices.append(a)
            a = _matrix(rng, rows, columns)
            a[rows // 2, :] *= scale
            matrices.append(a)
            a = _matrix(rng, rows, columns)
            a[:, columns // 2 :] *= scale
            matrices.append(a)
            a = _matrix(rng, rows, columns)
            a[rows // 2 :, :] *= scale
            matrices.append(a)
    for n in (2, 3, 4, 5, 6):
        for step in (1e-10, 1e-30, 1e-60, 1e-100, 1e10, 1e30, 1e60):
            for above in (1.0, 1e-8, 1e8, 1e-60, 1e60):
                with np.errstate(over="ignore", under="ignore"):
                    powers = np.power(step, np.arange(n))
                    d = rng.standard_normal(n) * powers
                    e = rng.standard_normal(n - 1) * powers[: n - 1] * above
                if np.all(np.isfinite(d)) and np.all(np.isfinite(e)):
                    matrices.append(_bidiagonal(d, e))
    for rows, columns in ((3, 3), (5, 4), (6, 6), (12, 7)):
        for step in (1e-20, 1e-40, 1e20, 1e40):
            a = _matrix(rng, rows, columns)
            by_column = np.power(step, np.arange(columns))
            by_row = np.power(step, np.arange(rows) / 2.0)[:, None]
            with np.errstate(over="ignore", under="ignore"):
                graded = [a * by_column, a * by_row, a * by_column * by_row]
            matrices += [matrix for matrix in graded if np.all(np.isfinite(matrix))]
    for n in (2, 3, 4, 6):
        for epsilon in (1e-5, 1e-8, 1e-12, 1e-15):
            ones = np.ones(n)
            last = ones.copy()
            last[-1] = epsilon
            first = ones.copy()
            first[0] = epsilon
            matrices += [
                _bidiagonal(ones, np.full(n - 1, epsilon)),
                _bidiagonal(ones + epsilon * rng.standard_normal(n), np.ones(n - 1)),
                _bidiagonal(np.full(n, epsilon), np.ones(n - 1)),
                _bidiagonal(last, np.ones(n - 1)),
                _bidiagonal(first, np.ones(n - 1)),
                _bidiagonal(first, rng.standard_normal(n - 1) * epsilon),
            ]
    return matrices


def _trust_region_matrices(rng: np.random.Generator) -> list[np.ndarray]:
    """Return matrices like the one ``least_squares`` decomposes: a Jacobian over a diagonal."""
    matrices = []
    for rows, columns in (
        (1, 1),
        (1, 2),
        (2, 2),
        (3, 2),
        (2, 4),
        (20, 4),
        (63, 4),
        (130, 4),
        (300, 3),
    ):
        scale = np.exp(rng.uniform(-6.0, 2.0, columns))
        for diagonal in (np.zeros(columns), np.exp(rng.uniform(-8.0, 1.0, columns))):
            matrices.append(np.vstack([_matrix(rng, rows, columns) * scale, np.diag(diagonal)]))
    return matrices


def _svd_cases() -> list[Case]:
    """Return the cases of the singular value decomposition."""
    rng = _rng(11)

    shapes = Case(
        "scipy/linalg/svd_each_random",
        svd_each,
        "scipy.linalg.svd(a, full_matrices=False) (dgesdd of OpenBLAS 0.3.30), one "
        "decomposition per element: every shape of 1 to 9 columns and up to 12 rows more "
        "than columns (both paths of dgesdd: a QR factorization first from int(11 n / 6) "
        "rows on), and wider and taller ones up to 25 columns and 600 rows. Standard normal "
        f"numbers of default_rng([{SEED}, 11]).",
    )
    sizes = [(columns + extra, columns) for columns in range(1, 10) for extra in range(13)]
    sizes += [
        (int(n + extra), int(n))
        for n, extra in zip(rng.integers(10, 26, 24), rng.integers(0, 30, 24))
    ]
    sizes += [(67, 4), (131, 4), (258, 4), (513, 4), (600, 3), (90, 16)]
    shapes.sweep("all shapes", ("a",), [_matrix(rng, rows, columns) for rows, columns in sizes])

    special = Case(
        "scipy/linalg/svd_each_special",
        svd_each,
        "scipy.linalg.svd(a, full_matrices=False), one decomposition per element, of "
        "matrices that reach the branches of the QR iteration: graded columns (zero shift, "
        "both directions of the chase), a zero column, equal columns, rank one, diagonal, "
        "bidiagonal, orthonormal columns, zeros, ones, the identity, matrices so small "
        "or large that dgesdd scales them, bidiagonal matrices of a few equal numbers and "
        "with zeros on the diagonal, and matrices whose rows, columns or diagonals differ "
        f"by hundreds of orders of magnitude. default_rng([{SEED}, 11]), [{SEED}, 20] and "
        f"[{SEED}, 21].",
    )
    special.sweep("branches", ("a",), _svd_matrices(rng))
    special.sweep("ties and zeros of a bidiagonal matrix", ("a",), _svd_tie_matrices(_rng(20)))
    special.sweep("numbers of very different size", ("a",), _svd_graded_matrices(_rng(21)))

    augmented = Case(
        "scipy/linalg/svd_each_trust_region",
        svd_each,
        "scipy.linalg.svd(a, full_matrices=False), one decomposition per element, of "
        "matrices built like the one least_squares decomposes in each iteration: a scaled "
        "Jacobian of m x n over a diagonal of n x n (also a zero diagonal), from one "
        f"residual on. default_rng([{SEED}, 11]).",
    )
    augmented.sweep("jacobian over diagonal", ("a",), _trust_region_matrices(rng))

    errors = Case(
        "scipy/linalg/svd_errors",
        svd,
        "scipy.linalg.svd(a, full_matrices=False) of arrays it rejects and of empty ones, "
        "and of stacks without matrices (ValueError of scipy's _apply_over_batch).",
    )
    errors.call("empty rows", np.zeros((0, 3)))
    errors.call("empty columns", np.zeros((4, 0)))
    errors.call("a batch of no matrices", np.ones((0, 2, 2)))
    errors.call("a batch of no matrices in the second dimension", np.ones((3, 0, 2, 2)))
    for label, array in (
        ("NaN", np.array([[1.0, np.nan], [0.5, 2.0]])),
        ("infinity", np.array([[1.0, 3.0], [-np.inf, 2.0]])),
        ("one dimension", np.array([1.0, 2.0, 3.0])),
        ("one dimension with NaN", np.array([1.0, np.nan])),
        ("no dimension", np.array(2.5)),
    ):
        errors.call(label, array)
    return [shapes, special, augmented, errors]


# --------------------------------------------------------------------------------------
# least_squares: the recorded functions
# --------------------------------------------------------------------------------------
RESIDUAL_FAILURE = "the residual function failed"

Residuals = Callable[[np.ndarray], np.ndarray]

_scipy_least_squares = scipy.optimize.least_squares


class _Trace:
    """A residual function that keeps the points it is asked for and what it returned."""

    def __init__(self, fun: Residuals) -> None:
        """Wrap the residual function ``fun``."""
        self.fun = fun
        self.points: list[np.ndarray] = []
        self.residuals: list[np.ndarray] = []

    def __call__(self, x: np.ndarray) -> np.ndarray:
        """Return ``fun(x)``; a call that raises leaves a point without residuals."""
        self.points.append(np.array(x, dtype=np.float64))
        value = self.fun(x)
        self.residuals.append(np.array(value, dtype=np.float64).reshape(-1))
        return value

    def arrays(self, parameters: int) -> tuple[np.ndarray, Any]:
        """Return the points and the residuals, one row per call.

        The residuals are a list of arrays if their number changes between calls.
        """
        points = np.array(self.points, dtype=np.float64).reshape(len(self.points), parameters)
        count = self.residuals[0].size if self.residuals else 0
        if any(residuals.size != count for residuals in self.residuals):
            return points, list(self.residuals)
        residuals = np.array(self.residuals, dtype=np.float64).reshape(len(self.residuals), count)
        return points, residuals


class _Replay:
    """The residual function of recorded evaluations, which must come in the recorded order."""

    def __init__(self, points: np.ndarray, residuals: Any) -> None:
        """Take the points and the residuals of ``_Trace.arrays``."""
        self.points = points
        self.residuals = residuals
        self.calls = 0

    def __call__(self, x: np.ndarray) -> np.ndarray:
        """Return the residuals recorded for this call.

        Raises:
            RuntimeError: If ``x`` is not, bit for bit, the point recorded for this call.
            ValueError: If the recorded call raised (a point without residuals).
        """
        index = self.calls
        self.calls += 1
        asked = np.asarray(x, dtype=np.float64)
        if index >= len(self.points) or asked.tobytes() != self.points[index].tobytes():
            raise RuntimeError(f"evaluation {index} is not the recorded one")
        if index >= len(self.residuals):
            raise ValueError(RESIDUAL_FAILURE)
        return np.array(self.residuals[index], dtype=np.float64)


def least_squares(
    points: np.ndarray,
    residuals: Any,
    x0: np.ndarray,
    lower: Any,
    upper: Any,
    options: dict[str, Any],
) -> dict[str, Any]:
    """Return ``scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), **options)``.

    The residual function is given by its evaluations: scipy must ask for ``points[k]`` in
    its ``k``-th call, bit for bit, and gets ``residuals[k]`` (a matrix, or a list of arrays
    if the number of residuals changes). A last point without residuals stands for a call
    in which the function raises ``ValueError``. So a replay
    proves every point scipy evaluates, in order, with the calls for the finite-difference
    Jacobian, without the residual function itself.

    The result has the fields of the ``OptimizeResult`` and ``evaluations``, the number of
    calls of the residual function.
    """
    replay = _Replay(points, residuals)
    with warnings.catch_warnings(), np.errstate(all="ignore"):
        warnings.simplefilter("ignore")
        fit = _scipy_least_squares(replay, x0, bounds=(lower, upper), **options)
    return {
        "x": np.array(fit.x),
        "cost": float(fit.cost),
        "fun": np.array(fit.fun),
        "jac": np.ascontiguousarray(fit.jac),
        "grad": np.array(fit.grad),
        "optimality": float(fit.optimality),
        "active_mask": [int(value) for value in fit.active_mask],
        "nfev": int(fit.nfev),
        "njev": None if fit.njev is None else int(fit.njev),
        "status": int(fit.status),
        "message": str(fit.message),
        "success": bool(fit.success),
        "evaluations": replay.calls,
    }


def least_squares_each(
    points: list[np.ndarray],
    residuals: list[np.ndarray],
    x0: list[np.ndarray],
    lower: list[Any],
    upper: list[Any],
    options: list[dict[str, Any]],
) -> dict[str, list[Any]]:
    """Return the fields of :func:`least_squares` for each problem, one list per field."""
    fits = [
        least_squares(*problem)
        for problem in zip(points, residuals, x0, lower, upper, options, strict=True)
    ]
    return {key: [fit[key] for fit in fits] for key in fits[0]}


# --------------------------------------------------------------------------------------
# least_squares: the cases
# --------------------------------------------------------------------------------------
@dataclass
class _Problem:
    """One call of ``least_squares`` with a residual function of Python."""

    label: str
    fun: Residuals
    x0: Any
    lower: Any
    upper: Any
    options: dict[str, Any] = field(default_factory=dict)
    # The termination status the call is recorded for; None for any, -1 for an exception.
    status: Optional[int] = None

    def traced(self) -> tuple[np.ndarray, Any]:
        """Run scipy on the function and return its evaluations."""
        trace = _Trace(self.fun)
        with warnings.catch_warnings(), np.errstate(all="ignore"), suppress(Exception):
            warnings.simplefilter("ignore")
            _scipy_least_squares(
                trace, self.x0, bounds=(_copied(self.lower), _copied(self.upper)), **self.options
            )
        return trace.arrays(np.atleast_1d(self.x0).size)


def _copied(value: Any) -> Any:
    """Return an array as a copy of its own, so that no two arguments share memory."""
    return np.array(value, dtype=np.float64) if isinstance(value, np.ndarray) else value


def _call(case: Case, problem: _Problem) -> None:
    """Record one call of a case, and check that it ends as the case says.

    Raises:
        RuntimeError: If the call ends with another status than the one it is recorded for.
    """
    points, residuals = problem.traced()
    arguments = (
        points,
        residuals,
        _copied(problem.x0),
        _copied(problem.lower),
        _copied(problem.upper),
        dict(problem.options),
    )
    try:
        status = case.call(problem.label, *arguments)["status"]
    except Exception:  # noqa: BLE001 - the case has recorded the exception as the outcome
        status = -1
    if problem.status is not None and status != problem.status:
        raise RuntimeError(
            f"case {case.name}, {problem.label!r}: status {status}, recorded for {problem.status}"
        )


def _sweep(case: Case, label: str, problems: list[_Problem]) -> dict[str, list[Any]]:
    """Record the problems as one sweep of ``least_squares_each`` and return the results."""
    traces = [problem.traced() for problem in problems]
    result: dict[str, list[Any]] = case.sweep(
        label,
        ("points", "residuals", "x0", "lower", "upper", "options"),
        [points for points, _ in traces],
        [residuals for _, residuals in traces],
        [_copied(problem.x0) for problem in problems],
        [_copied(problem.lower) for problem in problems],
        [_copied(problem.upper) for problem in problems],
        [dict(problem.options) for problem in problems],
    )
    return result


def _counts(values: list[Any]) -> str:
    """Return how often each value occurs, e.g. ``2 (31), 3 (4)``."""
    return ", ".join(f"{value} ({values.count(value)})" for value in sorted(set(values)))


def _rosenbrock(x: np.ndarray) -> np.ndarray:
    """Return the residuals of the Rosenbrock function."""
    return np.array([10.0 * (x[1] - x[0] ** 2), 1.0 - x[0]])


def _powell(x: np.ndarray) -> np.ndarray:
    """Return the residuals of Powell's singular function: no full rank at the solution."""
    return np.array(
        [
            x[0] + 10.0 * x[1],
            5.0**0.5 * (x[2] - x[3]),
            (x[1] - 2.0 * x[2]) ** 2,
            10.0**0.5 * (x[0] - x[3]) ** 2,
        ]
    )


def _decay(rng: np.random.Generator, count: int, truth: tuple[float, float, float]) -> Residuals:
    """Return the residuals of ``x0 * exp(-x1 * t) + x2`` on noisy samples with outliers."""
    t = np.linspace(0.0, 6.0, count)
    y = truth[0] * np.exp(-truth[1] * t) + truth[2] + rng.normal(0.0, 0.05, count)
    y[rng.integers(0, count, max(1, count // 10))] += rng.uniform(1.0, 3.0)

    def fun(x: np.ndarray) -> np.ndarray:
        return x[0] * np.exp(-x[1] * t) + x[2] - y

    return fun


def _network(
    rng: np.random.Generator, parameters: int, count: int, truth: np.ndarray, noise: float = 0.01
) -> Residuals:
    """Return the residuals of ``a @ tanh(b @ x + c)`` against noisy values of ``truth``."""
    hidden = max(1, int(rng.integers(parameters // 2 + 1, parameters + 3)))
    a = rng.standard_normal((count, hidden))
    b = rng.standard_normal((hidden, parameters)) * 0.7
    c = rng.standard_normal(hidden) * 0.3
    y = a @ np.tanh(b @ truth + c) + noise * rng.standard_normal(count)

    def fun(x: np.ndarray) -> np.ndarray:
        return a @ np.tanh(b @ x + c) - y

    return fun


def _linear(rng: np.random.Generator, parameters: int, count: int) -> Residuals:
    """Return the residuals ``a @ x - y`` of a linear problem."""
    a = rng.standard_normal((count, parameters))
    y = rng.standard_normal(count)

    def fun(x: np.ndarray) -> np.ndarray:
        return a @ x - y

    return fun


def _faulty(
    fun: Residuals, faults: dict[int, Optional[float]], after: Optional[int] = None
) -> Residuals:
    """Return ``fun`` with faults in chosen calls, counted from 0.

    In call ``k`` of ``faults`` the function raises ``ValueError`` (for None) or returns the
    value (NaN, an infinity) in one of its residuals. From call ``after`` on every call
    returns a NaN.
    """
    calls = 0

    def faulty(x: np.ndarray) -> np.ndarray:
        nonlocal calls
        index = calls
        calls += 1
        value = np.array(fun(x), dtype=np.float64)
        if index in faults:
            fault = faults[index]
            if fault is None:
                raise ValueError(RESIDUAL_FAILURE)
            value[index % value.size] = fault
        elif after is not None and index >= after:
            value[index % value.size] = np.nan
        return value

    return faulty


@contextmanager
def _captured_least_squares() -> Iterator[list[_Problem]]:
    """Collect the calls of ``scipy.optimize.least_squares`` by the reference.

    The reference imports ``least_squares`` inside ``fit_room_model``, so a patch of the
    attribute of ``scipy.optimize`` reaches it. Each call is kept as a problem whose
    residual function is the closure of the reference.
    """
    captured: list[_Problem] = []

    def recording(fun: Residuals, x0: np.ndarray, **options: Any) -> Any:
        lower, upper = options.pop("bounds")
        captured.append(
            _Problem(
                f"call {len(captured)}",
                fun,
                np.array(x0, dtype=np.float64),
                np.array(lower, dtype=np.float64),
                np.array(upper, dtype=np.float64),
                dict(options),
            )
        )
        return _scipy_least_squares(fun, x0, bounds=(lower, upper), **options)

    with patch.object(scipy.optimize, "least_squares", recording):
        yield captured


RoomHistory = tuple[list[Any], list[Optional[float]], list[Optional[float]], list[Optional[float]]]


def _room_times(samples: int) -> list[Any]:
    """Return the times of a preserved five-minute grid."""
    start = to_datetime("2026-01-05T00:00:00+01:00")
    return [start + to_duration(f"{5 * index} minutes") for index in range(samples)]


def _synthetic_room() -> RoomHistory:
    """Return the history of the fixture ``synthetic_room`` of ``tests/test_thermallearning.py``."""
    samples = 576
    outside = [5.0 + 3 * math.sin(k * 2 * math.pi / 288) for k in range(samples)]
    power = [900.0 + 700 * ((k // 12) % 2) + 400 * (k % 21 < 7) for k in range(samples)]
    a = np.array([[-0.42, 0.3], [0.075, -0.075]])
    values, vectors = np.linalg.eig(a)
    transition = vectors @ np.diag(np.exp(values / 12)) @ np.linalg.inv(vectors)
    state = np.array([20.0, 20.0])
    room: list[Optional[float]] = []
    for k in range(samples):
        room.append(float(state[0]))
        forcing = np.array([0.12 * outside[k] + 1.2 * power[k] / 1000, 0.0])
        equilibrium = np.linalg.solve(a, -forcing)
        state = equilibrium + transition @ (state - equilibrium)
    return _room_times(samples), room, list(outside), list(power)


def _thermostat_room(
    rng: np.random.Generator,
    samples: int,
    truth: tuple[float, float, float, float],
    resolution: Optional[float],
    gaps: int,
) -> RoomHistory:
    """Return a history of a room with a heater on a thermostat.

    The room follows the model of the reference with the rates ``truth`` (loss, exchange,
    capacity ratio, gain), the outdoor temperature a day's wave with a random walk. The
    measured room temperature has noise, is rounded to ``resolution`` like a sensor
    reports it, and misses ``gaps`` blocks of rows.
    """
    loss, exchange, ratio, gain = truth
    model = ThermalRC2Parameters(
        room_loss_per_hour=loss,
        room_mass_exchange_per_hour=exchange,
        mass_capacity_ratio=ratio,
        electric_gain_kelvin_per_kwh=gain,
    )
    transition = thermallearning.rc2_transition(model, 300)
    phase = rng.uniform(0.0, 6.0)
    outside = 3.0 + 6.0 * np.sin(np.arange(samples) * 2 * np.pi / 288 + phase)
    outside += rng.normal(0.0, 0.2, samples).cumsum() * 0.05
    state = np.array([20.0, 20.0])
    room = np.zeros(samples)
    power = np.zeros(samples)
    heating = False
    for index in range(samples):
        room[index] = state[0]
        if state[0] < 20.0:
            heating = True
        elif state[0] > 21.0:
            heating = False
        if rng.random() < 0.02:
            heating = not heating
        power[index] = 1500.0 + rng.uniform(-300.0, 300.0) if heating else 0.0
        state = (
            transition[:2, :2] @ state
            + transition[:2, 2] * power[index]
            + transition[:2, 3] * outside[index]
        )
    measured = room + rng.normal(0.0, 0.03, samples)
    if resolution is not None:
        measured = np.round(measured / resolution) * resolution
    room_c: list[Optional[float]] = [float(value) for value in measured]
    for _ in range(gaps):
        first = int(rng.integers(6, samples - 12))
        length = int(rng.integers(1, 7))
        room_c[first : first + length] = [None] * length
    return (
        _room_times(samples),
        room_c,
        [float(value) for value in outside],
        [float(value) for value in power],
    )


def _room_model_fits() -> list[_Problem]:
    """Return the calls of ``least_squares`` by ``fit_room_model`` on a set of histories."""
    rng = _rng(12)
    histories: list[tuple[RoomHistory, Literal["electric", "thermal"]]] = [
        (_synthetic_room(), "electric"),
        (_synthetic_room(), "thermal"),
    ]
    times, room, outside, power = _synthetic_room()
    room[60:66] = [None] * 6
    histories.append(((times, room, outside, power), "electric"))
    for samples in (288, 432, 576, 576, 864, 1152):
        for resolution in (None, 0.1):
            truth = (
                math.exp(rng.uniform(math.log(0.02), math.log(0.3))),
                math.exp(rng.uniform(math.log(0.05), math.log(1.5))),
                math.exp(rng.uniform(math.log(1.0), math.log(15.0))),
                math.exp(rng.uniform(math.log(0.2), math.log(5.0))),
            )
            gaps = int(rng.integers(0, 3))
            histories.append((_thermostat_room(rng, samples, truth, resolution, gaps), "electric"))
    # Rates outside of the bounds of the fit: the solution lies on a bound.
    for truth in ((0.05, 0.004, 3.0, 2.0), (0.1, 0.5, 0.15, 1.0), (0.2, 0.8, 45.0, 3.0)):
        histories.append((_thermostat_room(rng, 576, truth, None, 0), "electric"))

    with _captured_least_squares() as captured, warnings.catch_warnings():
        warnings.simplefilter("ignore")
        for (times, room, outside, power), basis in histories:
            # A fit that the reference rejects afterwards has still called least_squares.
            with suppress(ValueError):
                thermallearning.fit_room_model(times, room, outside, power, input_basis=basis)
    return captured


def _fit_room_model_case() -> Case:
    """Return the case of the calls of ``least_squares`` by ``fit_room_model``."""
    problems = _room_model_fits()
    case = Case(
        "scipy/optimize/least_squares_each_fit_room_model",
        least_squares_each,
        "placeholder",
    )
    results = _sweep(case, "captured", problems)
    residuals = sorted({fun.size for fun in results["fun"]})
    on_bound = sum(any(mask) for mask in results["active_mask"])
    case.description = (
        f"scipy.optimize.least_squares as thermallearning.fit_room_model called it "
        f"{len(problems)} times (method trf, bounds, loss soft_l1, f_scale 0.2, max_nfev 120, "
        "a 2-point Jacobian), captured while it ran, one fit per element: the history of "
        "the fixture synthetic_room of tests/test_thermallearning.py with both input bases "
        "and with missing rows, histories of 1 to 4 days of a room with a heater on a "
        "thermostat, with noise, with a sensor resolution of 0.1 K and with gaps, and three "
        "rooms whose rates lie outside of the bounds of the fit. The residual function is "
        "the recorded sequence of its evaluations. Termination status (fits): "
        f"{_counts(results['status'])}; nfev {min(results['nfev'])} to {max(results['nfev'])}; "
        f"{residuals[0]} to {residuals[-1]} residuals; {on_bound} solutions on a bound. "
        f"default_rng([{SEED}, 12])."
    )
    return case


def _termination_case(rng: np.random.Generator) -> Case:
    """Return the case with each reason for which the iteration ends."""
    case = Case(
        "scipy/optimize/least_squares_termination",
        least_squares,
        "scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), **options) for each "
        "termination status: 0 (max_nfev, also max_nfev=1, which evaluates nothing but the "
        "start and its Jacobian), 1 (gtol, also at the start, and after a step that "
        "satisfied ftol or xtol, whose status gtol replaces), 2 (ftol), 3 (xtol), 4 (both), "
        "with tolerances switched off by None and one below the machine epsilon, and a step "
        "of exactly zero (a ratio of reductions of 1). The residual function is the recorded "
        f"sequence of its evaluations (see the recorder). default_rng([{SEED}, 13]).",
    )
    decay = _decay(rng, 40, (2.5, 1.3, 0.5))
    start = np.array([1.0, 1.0, 0.0])
    low, high = np.array([0.0, 0.0, -5.0]), np.array([10.0, 10.0, 5.0])
    exact = _linear(rng, 3, 3)
    for problem in (
        _Problem("ftol", decay, start, low, high, {}, 2),
        _Problem("ftol with soft_l1", decay, start, low, high, {"loss": "soft_l1"}, 2),
        _Problem("xtol", decay, start, low, high, {"ftol": None, "gtol": None}, 3),
        _Problem(
            "xtol with soft_l1",
            decay,
            start,
            low,
            high,
            {"ftol": None, "gtol": None, "loss": "soft_l1", "f_scale": 0.5},
            3,
        ),
        _Problem(
            "ftol and xtol",
            decay,
            np.array([2.4, 1.25, 0.5]),
            low,
            high,
            {"ftol": 0.1, "xtol": 0.1},
            4,
        ),
        _Problem("gtol", _rosenbrock, np.array([-1.2, 1.0]), -3.0, 3.0, {}, 1),
        _Problem(
            "gtol only", decay, start, low, high, {"ftol": None, "xtol": None, "gtol": 1e-6}, 1
        ),
        _Problem(
            "gtol of a linear problem", exact, np.array([0.5, -0.5, 0.25]), -50.0, 50.0, {}, 1
        ),
        _Problem("gtol at the start", lambda x: x * 0.0, np.array([0.5, 2.0]), 0.0, 3.0, {}, 1),
        _Problem("a large gtol", decay, start, low, high, {"gtol": 1e3}, 1),
        _Problem("max_nfev", decay, start, low, high, {"max_nfev": 4}, 0),
        _Problem("max_nfev of 1", decay, start, low, high, {"max_nfev": 1}, 0),
        _Problem("max_nfev of 2", decay, start, low, high, {"max_nfev": 2}, 0),
        _Problem(
            "xtol just above epsilon",
            _network(rng, 1, 6, np.array([0.3])),
            np.array([2.9]),
            -3.0,
            3.0,
            {"ftol": None, "xtol": 2.3e-16, "gtol": None},
            3,
        ),
        _Problem("ftol below epsilon", decay, start, low, high, {"ftol": 1e-20}, None),
        _Problem(
            "only xtol above epsilon",
            decay,
            start,
            low,
            high,
            {"ftol": 1e-17, "gtol": 0.0, "xtol": 1e-10},
            3,
        ),
        _Problem("xtol None", decay, start, low, high, {"xtol": None}, 2),
        _Problem(
            "loose tolerances",
            decay,
            start,
            low,
            high,
            {"ftol": 1e-3, "xtol": 1e-3, "gtol": 1e-3},
            None,
        ),
        _Problem(
            "tight tolerances",
            decay,
            start,
            low,
            high,
            {"ftol": 1e-14, "xtol": 1e-14, "gtol": 1e-14},
            None,
        ),
        # A gradient of exactly zero: the step is zero, and so are both reductions.
        _Problem(
            "a step of zero",
            lambda x: np.array([x[0] - 1.0, 2.0]),
            np.array([1.0]),
            0.0,
            3.0,
            {"gtol": None},
            4,
        ),
        _Problem(
            "a step of zero without xtol",
            lambda x: np.array([x[0] - 1.0, 2.0]),
            np.array([1.0]),
            0.0,
            3.0,
            {"gtol": None, "xtol": None},
            2,
        ),
        # The same at a cost of zero: `0 < ftol * 0` does not hold, so only xtol ends it.
        _Problem(
            "a step of zero at a cost of zero",
            lambda x: np.array([x[0] - 1.0]),
            np.array([1.0]),
            0.0,
            3.0,
            {"gtol": None},
            3,
        ),
        _Problem(
            "a step of zero at a cost of zero without xtol",
            lambda x: np.array([x[0] - 1.0]),
            np.array([1.0]),
            0.0,
            3.0,
            {"gtol": None, "xtol": None},
            0,
        ),
        _Problem(
            "ftol of exactly epsilon",
            decay,
            start,
            low,
            high,
            {"ftol": float(np.finfo(float).eps), "xtol": None, "gtol": None, "max_nfev": 30},
        ),
        _Problem(
            "xtol of exactly epsilon",
            decay,
            start,
            low,
            high,
            {"ftol": None, "xtol": float(np.finfo(float).eps), "gtol": None, "max_nfev": 30},
        ),
        _Problem(
            "gtol of exactly epsilon",
            decay,
            start,
            low,
            high,
            {"ftol": None, "xtol": None, "gtol": float(np.finfo(float).eps), "max_nfev": 30},
        ),
    ):
        _call(case, problem)
    return case


def _bounds_case(rng: np.random.Generator) -> Case:
    """Return the case of the bounds: where the start and the solution lie."""
    case = Case(
        "scipy/optimize/least_squares_bounds",
        least_squares,
        "scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), **options) with the "
        "solution on lower bounds, on upper bounds and on both, the start on a bound, next "
        "to a bound and in a corner, bounds on one side only, scalar bounds, bounds a few "
        "floats apart, negative parameters and steps that are reflected at a bound. The "
        "residual function is the recorded sequence of its evaluations. "
        f"default_rng([{SEED}, 14]).",
    )
    decay = _decay(rng, 30, (2.5, 1.3, 0.5))
    truth = np.array([0.8, -0.6, 0.3, 1.1, -0.2])
    network = _network(rng, 5, 24, truth)
    inf = np.inf
    start = np.array([1.0, 1.0, 0.0])
    for problem in (
        _Problem(
            "solution on lower bounds",
            decay,
            np.array([4.0, 2.0, 1.5]),
            np.array([3.0, 1.5, 1.0]),
            np.array([10.0, 10.0, 5.0]),
        ),
        _Problem(
            "solution on upper bounds",
            decay,
            np.array([1.0, 0.5, 0.1]),
            np.array([0.0, 0.0, -5.0]),
            np.array([2.0, 1.0, 0.25]),
        ),
        _Problem(
            "solution on both",
            decay,
            np.array([2.9, 0.5, 0.1]),
            np.array([2.8, 0.0, -5.0]),
            np.array([10.0, 1.0, 5.0]),
        ),
        _Problem(
            "start on the lower bounds",
            decay,
            np.array([0.0, 0.0, -5.0]),
            np.array([0.0, 0.0, -5.0]),
            np.array([10.0, 10.0, 5.0]),
        ),
        _Problem(
            "start on the upper bounds",
            decay,
            np.array([10.0, 10.0, 5.0]),
            np.array([0.0, 0.0, -5.0]),
            np.array([10.0, 10.0, 5.0]),
        ),
        _Problem(
            "start next to bounds",
            decay,
            np.array([1e-11, 10.0 - 1e-12, 0.0]),
            np.array([0.0, 0.0, -5.0]),
            np.array([10.0, 10.0, 5.0]),
        ),
        _Problem("lower bounds only", decay, start, np.array([0.0, 0.0, -5.0]), inf),
        _Problem("upper bounds only", decay, start, -inf, np.array([10.0, 1.0, 0.25])),
        _Problem(
            "one bound of six", decay, np.array([1.0, 2.0, 0.0]), np.array([-inf, 1.6, -inf]), inf
        ),
        _Problem("one upper bound", decay, start, -inf, np.array([inf, inf, 0.2])),
        _Problem("scalar bounds", decay, start, -1.0, 1.25),
        _Problem(
            "bounds a few floats apart",
            decay,
            np.array([1.0, 1.0, -5.0]),
            np.array([1.0, 0.0, -5.0]),
            np.array([np.nextafter(1.0, 2.0), 10.0, np.nextafter(np.nextafter(-5.0, 0.0), 0.0)]),
        ),
        _Problem(
            "narrow bounds",
            decay,
            np.array([1.0, 1.0, 0.0]),
            np.array([1.0 - 1e-9, 1.0 - 4e-9, -1e-9]),
            np.array([1.0 + 3e-9, 1.0 + 1e-9, 2e-9]),
        ),
        _Problem(
            "negative parameters",
            network,
            -np.abs(truth) - 0.5,
            -4.0,
            np.array([-0.1, -0.2, -0.05, -0.3, -0.01]),
        ),
        _Problem("start in a corner", network, np.array([-2.0, 2.0, -2.0, 2.0, -2.0]), -2.0, 2.0),
        _Problem("a box around the start", network, truth + 0.4, truth + 0.3, truth + 0.5),
        _Problem(
            "a box next to the solution",
            network,
            truth + 0.011,
            truth + 0.01,
            truth + 0.02,
            {"loss": "soft_l1"},
        ),
        _Problem(
            "rosenbrock behind a bound",
            _rosenbrock,
            np.array([-1.2, 1.0]),
            np.array([-2.0, -1.0]),
            np.array([0.5, 2.0]),
        ),
        _Problem(
            "rosenbrock in a corner",
            _rosenbrock,
            np.array([2.0, 2.0]),
            np.array([1.5, -3.0]),
            np.array([3.0, 2.0]),
        ),
        _Problem(
            "rosenbrock with zero bounds",
            _rosenbrock,
            np.array([-0.5, 0.0]),
            np.array([-1.0, 0.0]),
            np.array([0.0, 4.0]),
        ),
        # The step of the Jacobian is 2^-26 here: it ends exactly on a bound.
        _Problem(
            "bounds one step of the Jacobian away",
            _rosenbrock,
            np.array([-1.0, 1.0]),
            np.array([-1.0 - 2.0**-26, 1.0 - 2.0**-26]),
            np.array([-1.0 + 2.0**-26, 1.0 + 2.0**-26]),
        ),
        _Problem(
            "upper bounds one step of the Jacobian away",
            _rosenbrock,
            np.array([-1.0, 1.0]),
            np.array([-3.0, -3.0]),
            np.array([-1.0 + 2.0**-26, 1.0 + 2.0**-26]),
        ),
        _Problem(
            "lower bounds one step of the Jacobian away",
            _rosenbrock,
            np.array([-1.0, 1.0]),
            np.array([-1.0 - 2.0**-26, 1.0 - 2.0**-26]),
            np.array([3.0, 3.0]),
        ),
        _Problem(
            "bounds less than a step of the Jacobian away",
            _rosenbrock,
            np.array([-1.0, 1.0]),
            np.array([-1.0 - 2.0**-27, 1.0 - 2.0**-28]),
            np.array([-1.0 + 2.0**-28, 1.0 + 2.0**-27]),
        ),
    ):
        _call(case, problem)
    return case


def _loss_and_scale_case(rng: np.random.Generator) -> Case:
    """Return the case of the losses and of ``x_scale``."""
    case = Case(
        "scipy/optimize/least_squares_loss_and_scale",
        least_squares,
        "scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), **options) with the "
        "losses linear and soft_l1 over values of f_scale, on data with outliers, and with "
        "x_scale as a scalar, as an array and as 'jac' (also with a parameter no residual "
        "depends on, whose scale is 1). The residual function is the recorded sequence of "
        f"its evaluations. default_rng([{SEED}, 15]).",
    )
    decay = _decay(rng, 50, (2.5, 1.3, 0.5))
    start = np.array([1.0, 1.0, 0.0])
    low, high = np.array([0.0, 0.0, -5.0]), np.array([10.0, 10.0, 5.0])
    truth = np.array([0.8, -0.6, 0.3, 1.1, -0.2, 0.5])
    network = _network(rng, 6, 37, truth, noise=0.2)

    def unused(x: np.ndarray) -> np.ndarray:
        return decay(x[:3])

    problems = [
        _Problem(
            f"soft_l1 with f_scale {f_scale}",
            decay,
            start,
            low,
            high,
            {"loss": "soft_l1", "f_scale": f_scale, "max_nfev": 40},
        )
        for f_scale in (0.2, 1.0, 0.01, 3.7, 1e-6, 1e6)
    ]
    problems += [
        _Problem(
            "linear with f_scale", decay, start, low, high, {"loss": "linear", "f_scale": 0.2}
        ),
        _Problem("x_scale of 0.1", decay, start, low, high, {"x_scale": 0.1}),
        _Problem("x_scale of 25", decay, start, low, high, {"x_scale": 25.0}),
        _Problem("x_scale array", decay, start, low, high, {"x_scale": np.array([10.0, 0.1, 3.0])}),
        _Problem(
            "x_scale array and soft_l1",
            decay,
            start,
            low,
            high,
            {"x_scale": np.array([0.01, 2.0, 30.0]), "loss": "soft_l1", "f_scale": 0.3},
        ),
        _Problem("x_scale jac", decay, start, low, high, {"x_scale": "jac"}),
        _Problem(
            "x_scale jac and soft_l1",
            decay,
            start,
            low,
            high,
            {"x_scale": "jac", "loss": "soft_l1", "f_scale": 0.2},
        ),
        _Problem(
            "x_scale jac of six parameters",
            network,
            truth * 0.0 + 0.1,
            -3.0,
            3.0,
            {"x_scale": "jac"},
        ),
        _Problem(
            "x_scale jac on bounds",
            network,
            truth * 0.0 + 0.1,
            -0.5,
            0.5,
            {"x_scale": "jac", "loss": "soft_l1"},
        ),
        _Problem(
            "x_scale jac with an unused parameter",
            unused,
            np.array([1.0, 1.0, 0.0, 0.5]),
            np.array([0.0, 0.0, -5.0, 0.0]),
            np.array([10.0, 10.0, 5.0, 1.0]),
            {"x_scale": "jac"},
        ),
        _Problem("x_scale None", decay, start, low, high, {"x_scale": None}),
        _Problem(
            "soft_l1 of the network",
            network,
            truth * 0.0 + 0.1,
            -3.0,
            3.0,
            {"loss": "soft_l1", "f_scale": 0.1},
        ),
    ]
    for problem in problems:
        _call(case, problem)
    return case


def _shapes_case(rng: np.random.Generator) -> Case:
    """Return the case of the numbers of parameters and residuals."""
    case = Case(
        "scipy/optimize/least_squares_shapes",
        least_squares,
        "scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), **options) for one "
        "parameter, one residual, no residual, fewer residuals than parameters (never full "
        "rank; from fewer than 5/6 of them on dgesdd takes its other path), a Jacobian that "
        "loses its rank at the solution, 25 parameters (the limit of the port), 700 "
        "residuals, a start of zeros (a trust region of radius 1) and a scalar start. The "
        "residual function is the recorded sequence of its evaluations. "
        f"default_rng([{SEED}, 16]).",
    )
    problems = [
        _Problem(
            "one parameter", _network(rng, 1, 9, np.array([0.4])), np.array([-1.0]), -2.0, 2.0
        ),
        _Problem(
            "one parameter and soft_l1",
            _network(rng, 1, 30, np.array([0.4]), 0.3),
            np.array([1.5]),
            -2.0,
            2.0,
            {"loss": "soft_l1"},
        ),
        _Problem(
            "one parameter on its bound",
            _network(rng, 1, 9, np.array([0.4])),
            np.array([-1.0]),
            -2.0,
            0.1,
        ),
        _Problem(
            "one parameter, one residual",
            lambda x: np.array([x[0] * x[0] - 2.0]),
            np.array([1.0]),
            0.0,
            3.0,
        ),
        _Problem(
            "a scalar start", lambda x: np.array([x[0] * x[0] - 2.0, x[0] - 1.4]), 1.0, 0.0, 3.0
        ),
        _Problem(
            "one residual", lambda x: np.array([x[0] * x[1] - 1.0]), np.array([0.5, 0.5]), 0.0, 3.0
        ),
        _Problem(
            "one residual and soft_l1",
            lambda x: np.array([x[0] * x[1] + x[2] - 1.0]),
            np.array([0.5, 0.5, 2.0]),
            0.0,
            3.0,
            {"loss": "soft_l1"},
        ),
        _Problem("no residual", lambda x: np.array([]), np.array([0.5, 0.5]), 0.0, 3.0, {}, 1),
        _Problem(
            "no residual and no gtol",
            lambda x: np.array([]),
            np.array([0.5, 0.5]),
            0.0,
            3.0,
            {"gtol": None},
        ),
        _Problem(
            "no residual and soft_l1",
            lambda x: np.array([]),
            np.array([0.5, 0.5]),
            0.0,
            3.0,
            {"loss": "soft_l1"},
            1,
        ),
        _Problem("powell", _powell, np.array([3.0, -1.0, 0.0, 1.0]), -4.0, 4.0),
        _Problem(
            "powell with tight tolerances",
            _powell,
            np.array([3.0, -1.0, 0.0, 1.0]),
            -4.0,
            4.0,
            {"ftol": 1e-15, "xtol": 1e-15, "gtol": 1e-15, "max_nfev": 60},
        ),
        _Problem(
            "powell and soft_l1",
            _powell,
            np.array([3.0, -1.0, 0.5, 1.0]),
            np.array([-4.0, -4.0, 0.2, -4.0]),
            4.0,
            {"loss": "soft_l1"},
        ),
        _Problem(
            "a start of zeros",
            _network(rng, 4, 12, np.array([0.5, -0.5, 0.2, 0.1])),
            np.zeros(4),
            -1.0,
            1.0,
        ),
        _Problem(
            "a start of negative zeros",
            _network(rng, 3, 12, np.array([0.5, -0.5, 0.2])),
            -np.zeros(3),
            -1.0,
            1.0,
        ),
        _Problem(
            "equal columns",
            lambda x: np.array(
                [x[0] + x[1] - 1.0, 2.0 * (x[0] + x[1]) - 2.5, (x[0] + x[1]) ** 2 - 1.0]
            ),
            np.array([0.2, 0.1]),
            -1.0,
            2.0,
        ),
    ]
    for parameters, count in (
        (2, 1),
        (5, 2),
        (6, 5),
        (7, 6),
        (12, 4),
        (12, 9),
        (12, 10),
        (25, 8),
        (25, 21),
        (25, 40),
        (3, 700),
        (9, 9),
        (16, 100),
    ):
        truth = rng.uniform(-1.0, 1.0, parameters)
        problems.append(
            _Problem(
                f"{parameters} parameters, {count} residuals",
                _network(rng, parameters, count, truth),
                truth * 0.0 + 0.05,
                -1.5,
                1.5,
                {"max_nfev": 40 if parameters < 12 else 12},
            )
        )
    for problem in problems:
        _call(case, problem)
    return case


def _nonfinite_case(rng: np.random.Generator) -> Case:
    """Return the case of residuals that are not finite and of functions that raise."""
    case = Case(
        "scipy/optimize/least_squares_nonfinite",
        least_squares,
        "scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), **options) with a "
        "residual function that returns NaN or an infinity, or raises ValueError, in a "
        "chosen call: at the start (an exception, after the Jacobian was evaluated), in the "
        "first Jacobian and in a later one (the exception of scipy.linalg.svd), at a tried "
        "step (the trust region shrinks), at every tried step (until max_nfev), and in a "
        "region of the parameters (the root of a negative number). The residual function is "
        f"the recorded sequence of its evaluations. default_rng([{SEED}, 17]).",
    )
    decay = _decay(rng, 20, (2.5, 1.3, 0.5))
    start = np.array([1.0, 1.0, 0.0])
    low, high = np.array([0.0, 0.0, -5.0]), np.array([10.0, 10.0, 5.0])
    nan, inf = np.nan, np.inf

    def root(x: np.ndarray) -> np.ndarray:
        return np.array([np.sqrt(x[0] - 1.0) - 0.2, x[1] - 2.0 * x[0], x[0] * x[1] - 3.0])

    def pole(x: np.ndarray) -> np.ndarray:
        return np.array([1.0 / (x[0] - 1.0) + 1.0, x[1] - x[0]])

    problems = [
        _Problem("NaN at the start", _faulty(decay, {0: nan}), start, low, high, {}, -1),
        _Problem("infinity at the start", _faulty(decay, {0: inf}), start, low, high, {}, -1),
        _Problem("NaN in the first Jacobian", _faulty(decay, {2: nan}), start, low, high, {}, -1),
        _Problem(
            "infinity in the first Jacobian", _faulty(decay, {1: -inf}), start, low, high, {}, -1
        ),
        _Problem(
            "NaN in the first Jacobian, max_nfev of 1",
            _faulty(decay, {3: nan}),
            start,
            low,
            high,
            {"max_nfev": 1},
            0,
        ),
        _Problem("NaN at the first step", _faulty(decay, {4: nan}), start, low, high),
        _Problem(
            "infinity at the first step",
            _faulty(decay, {4: inf}),
            start,
            low,
            high,
            {"loss": "soft_l1"},
        ),
        _Problem(
            "NaN at the first steps", _faulty(decay, {4: nan, 5: -inf, 6: nan}), start, low, high
        ),
        _Problem(
            "NaN at every step", _faulty(decay, {}, after=4), start, low, high, {"max_nfev": 9}, 0
        ),
        _Problem("NaN in the second Jacobian", _faulty(decay, {6: nan}), start, low, high, {}, -1),
        _Problem(
            "infinity in the second Jacobian",
            _faulty(decay, {7: inf}),
            start,
            low,
            high,
            {"loss": "soft_l1"},
            -1,
        ),
        _Problem("NaN at later steps", _faulty(decay, {8: nan, 13: nan}), start, low, high),
        _Problem(
            "NaN at every step until the default max_nfev",
            _faulty(decay, {}, after=4),
            start,
            low,
            high,
            {},
            0,
        ),
        _Problem("raises at the start", _faulty(decay, {0: None}), start, low, high, {}, -1),
        _Problem(
            "raises in the first Jacobian", _faulty(decay, {2: None}), start, low, high, {}, -1
        ),
        _Problem("raises at the first step", _faulty(decay, {4: None}), start, low, high, {}, -1),
        _Problem(
            "raises in the second Jacobian", _faulty(decay, {7: None}), start, low, high, {}, -1
        ),
        _Problem("raises at a later step", _faulty(decay, {13: None}), start, low, high, {}, -1),
        _Problem("the root of a negative number", root, np.array([1.5, 3.5]), 0.0, 5.0),
        _Problem(
            "the root of a negative number at the start",
            root,
            np.array([0.5, 3.5]),
            0.0,
            5.0,
            {},
            -1,
        ),
        _Problem("a pole", pole, np.array([1.5, 3.5]), np.array([1.0, 0.0]), 5.0),
        _Problem(
            "huge residuals",
            lambda x: np.array([1e200 * x[0], 1e200 * (x[1] - 0.5)]),
            np.array([1.5, 3.5]),
            0.0,
            5.0,
        ),
        _Problem(
            "residuals whose squares overflow",
            lambda x: np.array([1e160 * x[0], x[1] - 0.5]),
            np.array([1.5, 3.5]),
            0.0,
            5.0,
            {"max_nfev": 12},
        ),
        # The decomposition of a matrix of zeros: steps of NaN, which the function is asked for.
        _Problem(
            "a Jacobian of zeros without gtol",
            lambda x: np.array([1.0, 2.0, 0.5]),
            np.array([1.0, 2.0]),
            0.0,
            3.0,
            {"gtol": None, "max_nfev": 6},
        ),
        _Problem(
            "a Jacobian of zeros",
            lambda x: np.array([1.0, 2.0, 0.5]),
            np.array([1.0, 2.0]),
            0.0,
            3.0,
            {},
            1,
        ),
    ]
    for problem in problems:
        _call(case, problem)
    return case


def _errors_case(rng: np.random.Generator) -> Case:
    """Return the case of the arguments scipy rejects."""
    case = Case(
        "scipy/optimize/least_squares_errors",
        least_squares,
        "scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), **options) with "
        "arguments it rejects, each with the class and the message of its exception, in the "
        "order scipy checks them: max_nfev, the shapes and the order of the bounds, a start "
        "outside of them, x_scale, the tolerances. None of them evaluates the residual "
        f"function. default_rng([{SEED}, 18]).",
    )
    decay = _decay(rng, 12, (2.5, 1.3, 0.5))
    start = np.array([1.0, 1.0, 0.0])
    low, high = np.array([0.0, 0.0, -5.0]), np.array([10.0, 10.0, 5.0])
    nan, inf = np.nan, np.inf
    none = {"ftol": None, "xtol": None, "gtol": None}
    for label, x0, lower, upper, options in (
        ("max_nfev of 0", start, low, high, {"max_nfev": 0}),
        ("negative max_nfev", start, low, high, {"max_nfev": -3}),
        ("max_nfev of 0 before the bounds", start, high, low, {"max_nfev": 0}),
        ("lower bounds of another length", start, np.array([0.0, 0.0]), high, {}),
        ("upper bounds of another length", start, low, np.array([10.0, 10.0, 5.0, 1.0]), {}),
        ("a lower bound of one element", start, np.array([0.0]), high, {}),
        ("bounds of another length before their order", start, np.array([20.0, 0.0]), high, {}),
        ("equal bounds", start, np.array([0.0, 1.0, -5.0]), np.array([10.0, 1.0, 5.0]), {}),
        ("lower above upper", start, np.array([0.0, 2.0, -5.0]), np.array([10.0, 1.0, 5.0]), {}),
        ("scalar bounds in the wrong order", start, 2.0, -2.0, {}),
        ("infinite bounds in the wrong order", start, inf, -inf, {}),
        ("start below a bound", np.array([1.0, -0.5, 0.0]), low, high, {}),
        ("start above a bound", np.array([1.0, 1.0, 5.5]), low, high, {}),
        ("NaN in the start", np.array([1.0, nan, 0.0]), low, high, {}),
        ("order of the bounds before the start", np.array([1.0, -0.5, 0.0]), high, low, {}),
        ("x_scale of 0", start, low, high, {"x_scale": 0.0}),
        ("negative x_scale", start, low, high, {"x_scale": np.array([1.0, -1.0, 1.0])}),
        ("infinite x_scale", start, low, high, {"x_scale": inf}),
        ("NaN x_scale", start, low, high, {"x_scale": np.array([1.0, 1.0, nan])}),
        ("x_scale of another length", start, low, high, {"x_scale": np.array([1.0, 2.0])}),
        ("x_scale of one element", start, low, high, {"x_scale": np.array([2.0])}),
        ("invalid x_scale of another length", start, low, high, {"x_scale": np.array([1.0, 0.0])}),
        ("start outside before x_scale", np.array([1.0, -0.5, 0.0]), low, high, {"x_scale": 0.0}),
        ("no tolerance", start, low, high, none),
        ("tolerances below epsilon", start, low, high, {"ftol": 1e-17, "xtol": 0.0, "gtol": 2e-16}),
        ("x_scale before the tolerances", start, low, high, {**none, "x_scale": -1.0}),
    ):
        _call(case, _Problem(label, decay, x0, lower, upper, options, -1))
    return case


def _random_problem(rng: np.random.Generator, index: int) -> _Problem:
    """Return a random problem that ends without an exception."""
    parameters = int(rng.integers(1, 9))
    count = int(rng.integers(max(1, parameters - 3), 4 * parameters + 6))
    truth = rng.uniform(-1.2, 1.2, parameters)
    fun = _network(rng, parameters, count, truth, noise=float(rng.choice([0.0, 0.01, 0.3])))
    kind = index % 4
    if kind == 0:  # wide bounds
        lower: Any = -3.0
        upper: Any = 3.0
        x0 = rng.uniform(-1.0, 1.0, parameters)
    elif kind == 1:  # a box that cuts off part of the solution
        lower = truth - rng.uniform(-0.3, 0.6, parameters)
        upper = lower + rng.uniform(0.05, 1.5, parameters)
        x0 = lower + (upper - lower) * rng.uniform(0.0, 1.0, parameters)
    elif kind == 2:  # bounds on one side
        lower = np.where(
            rng.random(parameters) < 0.5, truth - rng.uniform(-0.2, 1.0, parameters), -np.inf
        )
        upper = np.where(np.isfinite(lower), np.inf, truth + rng.uniform(-0.2, 1.0, parameters))
        x0 = np.where(
            np.isfinite(lower),
            lower + rng.uniform(0.0, 1.0, parameters),
            upper - rng.uniform(0.0, 1.0, parameters),
        )
    else:  # a start on the bounds
        lower = truth - rng.uniform(0.1, 1.0, parameters)
        upper = truth + rng.uniform(0.1, 1.0, parameters)
        x0 = np.where(rng.random(parameters) < 0.5, lower, upper)
    options: dict[str, Any] = {"max_nfev": int(rng.integers(3, 60))}
    if rng.random() < 0.5:
        options |= {"loss": "soft_l1", "f_scale": float(rng.choice([0.05, 0.2, 1.0, 4.0]))}
    scale = int(rng.integers(0, 4))
    if scale == 1:
        options["x_scale"] = "jac"
    elif scale == 2:
        options["x_scale"] = np.exp(rng.uniform(-3.0, 3.0, parameters))
    if rng.random() < 0.3:
        tolerance = float(rng.choice([1e-4, 1e-12]))
        options |= {"ftol": tolerance, "xtol": tolerance, "gtol": tolerance}
    return _Problem(f"problem {index}", fun, x0, lower, upper, options)


def _random_case(rng: np.random.Generator) -> Case:
    """Return the case of random problems."""
    problems = [_random_problem(rng, index) for index in range(120)]
    case = Case("scipy/optimize/least_squares_each_random", least_squares_each, "placeholder")
    results = _sweep(case, "random problems", problems)
    on_bound = sum(any(mask) for mask in results["active_mask"])
    case.description = (
        "scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), **options), one call "
        f"per element, on {len(problems)} random problems: residuals a @ tanh(b @ x + c) - y "
        "of 1 to 8 parameters and up to 3 fewer or 4 times as many residuals, with wide "
        "bounds, a box that cuts off the solution, bounds on one side and a start on the "
        "bounds; loss linear or soft_l1, x_scale 1, 'jac' or an array, max_nfev of 3 to 59, "
        "default, loose or tight tolerances. The residual function is the recorded sequence "
        f"of its evaluations. Termination status (problems): {_counts(results['status'])}; "
        f"{on_bound} solutions on a bound. default_rng([{SEED}, 19])."
    )
    return case


# --------------------------------------------------------------------------------------
# least_squares: one residual, tight bounds, f_scale, a changing number of residuals
# --------------------------------------------------------------------------------------
def _constant(*values: float) -> Residuals:
    """Return a residual function that does not depend on the parameters."""

    def fun(x: np.ndarray) -> np.ndarray:
        return np.array(values, dtype=np.float64)

    return fun


def _away_from_start(value: float, at_start: float) -> Residuals:
    """Return one residual: ``at_start`` while the first parameter is 0, else ``value``."""

    def fun(x: np.ndarray) -> np.ndarray:
        return np.array([value if x[0] != 0.0 else at_start])

    return fun


# The two orders of the memory of an array.
_MEMORY_ORDERS: tuple[Literal["C", "F"], ...] = ("C", "F")


def _negated(fun: Residuals) -> Residuals:
    """Return a residual function with the other sign."""

    def negated(x: np.ndarray) -> np.ndarray:
        return -fun(x)

    return negated


def _one_residual_case(rng: np.random.Generator) -> Case:
    """Return the case of the products of numpy for one residual and for one parameter."""
    case = Case(
        "scipy/optimize/least_squares_one_residual",
        least_squares,
        "scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), **options) with one "
        "residual or one parameter, where numpy's dot does not call dgemv: a matrix of one "
        "column times a vector of one element is daxpy into zeros (a product of -0.0 gives "
        "+0.0, a multiplier of 0 leaves the zeros also for NaN and infinity, a product that "
        "underflows keeps its sign in the first 16 elements only), and one element times one "
        "element is a plain product (-0.0 stays). A residual of -0.0 with 1 to 5 parameters "
        "of -0.0; a Jacobian with NaN or an infinity and a residual of 0 (status 1, the "
        "gradient is 0) or of 1 (ValueError of svd), also for one parameter (always "
        "ValueError); gradients that underflow for 2 to 25 parameters; fits of one residual "
        "with 16 to 25 parameters and of one parameter with 2 to 40 residuals. The residual "
        f"function is the recorded sequence of its evaluations. default_rng([{SEED}, 20]).",
    )
    nan, inf = np.nan, np.inf
    problems = [
        _Problem("-0.0 at a start of -0.0", _constant(-0.0), np.array([-0.0]), -2.0, 2.0, {}, 1),
        _Problem(
            "-0.0 at a start of -0.0, soft_l1",
            _constant(-0.0),
            np.array([-0.0]),
            -2.0,
            2.0,
            {"loss": "soft_l1"},
            1,
        ),
        _Problem("0.0 at a start of -0.0", _constant(0.0), np.array([-0.0]), -2.0, 2.0, {}, 1),
        _Problem("-0.0 at a start of 1", _constant(-0.0), np.array([1.0]), -2.0, 2.0, {}, 1),
    ]
    for parameters in (2, 3, 4, 5):
        for loss in ("linear", "soft_l1"):
            problems.append(
                _Problem(
                    f"-0.0 with {parameters} parameters of -0.0, {loss}",
                    _constant(-0.0),
                    -np.zeros(parameters),
                    -2.0,
                    2.0,
                    {"loss": loss},
                    1,
                )
            )
    for parameters in (1, 2, 3):
        for value in (nan, inf, -inf):
            for at_start in (0.0, -0.0, 1.0, -1.0):
                problems.append(
                    _Problem(
                        f"{value} away from the start, {at_start} at it, {parameters} parameters",
                        _away_from_start(value, at_start),
                        np.zeros(parameters),
                        -2.0,
                        2.0,
                    )
                )
    for parameters in (2, 15, 16, 17, 18, 25):
        weights = rng.uniform(0.5, 2.0, parameters)

        def tiny(x: np.ndarray, weights: np.ndarray = weights) -> np.ndarray:
            return np.array([1e-170 * (1.0 - weights @ x)])

        problems.append(
            _Problem(
                f"a gradient that underflows, {parameters} parameters",
                tiny,
                np.zeros(parameters),
                -2.0,
                2.0,
                {},
                1,
            )
        )
        problems.append(
            _Problem(
                f"a gradient that underflows the other way, {parameters} parameters",
                _negated(tiny),
                np.zeros(parameters),
                -2.0,
                2.0,
                {"loss": "soft_l1"},
                1,
            )
        )
    for parameters in (16, 17, 20, 25):
        truth = rng.uniform(-1.0, 1.0, parameters)
        problems.append(
            _Problem(
                f"one residual, {parameters} parameters",
                _network(rng, parameters, 1, truth),
                truth * 0.0 + 0.05,
                -1.5,
                1.5,
                {"max_nfev": 8},
            )
        )
    for count in (2, 3, 15, 16, 17, 20, 33, 40):
        problems.append(
            _Problem(
                f"one parameter, {count} residuals",
                _network(rng, 1, count, np.array([0.4]), 0.2),
                np.array([float(rng.uniform(-1.5, 1.5))]),
                -2.0,
                float(rng.choice([2.0, 0.3])),
                {"loss": str(rng.choice(["linear", "soft_l1"]))},
            )
        )
    problems.append(
        _Problem(
            "one parameter, constant residuals",
            _constant(1.0, -2.0, 0.5),
            np.array([0.5]),
            0.0,
            3.0,
            {},
            1,
        )
    )
    for problem in problems:
        _call(case, problem)
    return case


def _tight_bounds_case() -> Case:
    """Return the case of bounds whose middle is not a float between them."""
    case = Case(
        "scipy/optimize/least_squares_tight_bounds",
        least_squares,
        "scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), **options) with a "
        "start on a bound and bounds nearer than 1e-10 of their size: make_strictly_feasible "
        "moves the start to 0.5 * (lower + upper). Where that sum overflows the start is "
        "infinite, the residual function is called with it once, and approx_derivative "
        "raises ValueError('`x0` violates bound constraints.') before it evaluates a column "
        "(1e308 and its next float, the same below zero, the second of two parameters, a "
        "start on the upper bound). Where the sum does not overflow the fit runs: bounds one "
        "float apart, 1e-10 apart at 0 (the moved start lies exactly on the other bound and "
        "stays there), and a start within 1e-10 of a bound that is not on it. The residual "
        "function is the recorded sequence of its evaluations.",
    )
    huge = 1e308
    above = float(np.nextafter(huge, np.inf))

    def line(x: np.ndarray) -> np.ndarray:
        return np.array([x[0] - 0.3, 2.0 * x[-1] + 0.1, 0.5])

    problems = [
        _Problem("1e308 and its next float", _constant(1.0), np.array([huge]), huge, above, {}, -1),
        _Problem(
            "1e308 and its next float, start on the upper bound",
            _constant(1.0),
            np.array([above]),
            huge,
            above,
            {},
            -1,
        ),
        _Problem(
            "-1e308 and its next float", _constant(1.0), np.array([-huge]), -above, -huge, {}, -1
        ),
        _Problem(
            "-1e308 and its next float, start on the lower bound",
            _constant(1.0),
            np.array([-above]),
            -above,
            -huge,
            {},
            -1,
        ),
        _Problem(
            "the second of two parameters",
            line,
            np.array([0.5, huge]),
            np.array([0.0, huge]),
            np.array([1.0, above]),
            {},
            -1,
        ),
        _Problem(
            "1e308 and 1e308 * (1 + 5e-11)",
            _constant(1.0, 2.0),
            np.array([huge]),
            huge,
            huge * (1.0 + 5e-11),
            {"loss": "soft_l1"},
            -1,
        ),
        _Problem(
            "8e307 and its next float: the middle is finite",
            line,
            np.array([8e307]),
            8e307,
            float(np.nextafter(8e307, np.inf)),
            {"max_nfev": 6},
        ),
        _Problem("1 and its next float", line, np.array([1.0]), 1.0, float(np.nextafter(1.0, 2.0))),
        _Problem("a start of 0 in [0, 1e-10]", line, np.array([0.0]), 0.0, 1e-10),
        _Problem("a start of 0 in [-1e-10, 0]", line, np.array([0.0]), -1e-10, 0.0),
        _Problem("a start of 0 in [0, 2e-10]", line, np.array([0.0]), 0.0, 2e-10),
        _Problem("a start of 5e-11 in [0, 1]", line, np.array([5e-11]), 0.0, 1.0),
        _Problem("a start of 1e-10 in [0, 1]", line, np.array([1e-10]), 0.0, 1.0),
        _Problem(
            "a start of 0.25 in [0, 1] with xtol of 0.25",
            _constant(1.0),
            np.array([0.25]),
            0.0,
            1.0,
            {"xtol": 0.25},
        ),
        _Problem(
            "a start of 0.75 in [0, 1] with xtol of 0.25",
            _constant(1.0),
            np.array([0.75]),
            0.0,
            1.0,
            {"xtol": 0.25},
        ),
    ]
    for problem in problems:
        _call(case, problem)
    return case


def _f_scale_case(rng: np.random.Generator) -> Case:
    """Return the case of the values of ``f_scale`` whose square is no float."""
    case = Case(
        "scipy/optimize/least_squares_f_scale",
        least_squares,
        "scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), **options) with "
        "f_scale beyond the root of the largest float: f_scale ** 2 of a Python float raises "
        "OverflowError(34, 'Numerical result out of range') where least_squares computes "
        "the cost of the start, after the start and its Jacobian were evaluated (also "
        "without any residual, and before a Jacobian of NaN is looked at; residuals that "
        "are not finite at the start raise first). The linear loss does not use f_scale. "
        "The largest f_scale whose square is a float, a square that underflows to 0, "
        "f_scale of 0 (ValueError of svd), infinite (status 0, a cost of NaN) and NaN. The "
        f"residual function is the recorded sequence of its evaluations. "
        f"default_rng([{SEED}, 21]).",
    )
    decay = _decay(rng, 12, (2.5, 1.3, 0.5))
    start = np.array([1.0, 1.0, 0.0])
    low, high = np.array([0.0, 0.0, -5.0]), np.array([10.0, 10.0, 5.0])
    largest = 1.3407807929942596e154  # the largest float whose square is finite
    soft = {"loss": "soft_l1", "max_nfev": 12}

    def identity(x: np.ndarray) -> np.ndarray:
        return np.array(x, dtype=np.float64)

    problems = [
        _Problem("1e200", identity, np.array([1.0]), 0.0, 2.0, {**soft, "f_scale": 1e200}, -1),
        _Problem("-1e200", identity, np.array([1.0]), 0.0, 2.0, {**soft, "f_scale": -1e200}, -1),
        _Problem(
            "1e200 with three parameters", decay, start, low, high, {**soft, "f_scale": 1e200}, -1
        ),
        _Problem(
            "the next float after the largest",
            decay,
            start,
            low,
            high,
            {**soft, "f_scale": float(np.nextafter(largest, np.inf))},
            -1,
        ),
        _Problem("the largest", decay, start, low, high, {**soft, "f_scale": largest}),
        _Problem("1e200 with the linear loss", decay, start, low, high, {"f_scale": 1e200}),
        _Problem(
            "1e200 without residuals",
            lambda x: np.array([]),
            np.array([0.5, 0.5]),
            0.0,
            3.0,
            {**soft, "f_scale": 1e200},
            -1,
        ),
        _Problem(
            "1e200 and NaN at the start",
            _faulty(decay, {0: np.nan}),
            start,
            low,
            high,
            {**soft, "f_scale": 1e200},
            -1,
        ),
        _Problem(
            "1e200 and NaN in the first Jacobian",
            _faulty(decay, {2: np.nan}),
            start,
            low,
            high,
            {**soft, "f_scale": 1e200},
            -1,
        ),
        _Problem("1e-200", identity, np.array([1.0]), 0.0, 2.0, {**soft, "f_scale": 1e-200}, -1),
        _Problem("0", identity, np.array([1.0]), 0.0, 2.0, {**soft, "f_scale": 0.0}, -1),
        _Problem("infinite", identity, np.array([1.0]), 0.0, 2.0, {**soft, "f_scale": np.inf}, 0),
        _Problem("NaN", identity, np.array([1.0]), 0.0, 2.0, {**soft, "f_scale": np.nan}),
        _Problem("1e150", decay, start, low, high, {**soft, "f_scale": 1e150}),
    ]
    for problem in problems:
        _call(case, problem)
    return case


def _residual_counts_case(rng: np.random.Generator) -> Case:
    """Return the case of a residual function whose number of residuals changes."""
    case = Case(
        "scipy/optimize/least_squares_residual_counts",
        least_squares,
        "scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), **options) with a "
        "residual function that returns another number of residuals in some calls (the "
        "label gives the numbers by call; the last one holds for all later calls). numpy "
        "broadcasts one residual to many and raises for the rest: a column of a Jacobian "
        "with another count than its point raises 'operands could not be broadcast "
        "together' at once, one residual at the point and several in a column raise 'could "
        "not broadcast input array' after all columns; a tried step with another count is "
        "compared by its cost (soft_l1 stores it into the array of the first count and "
        "raises unless it has one residual), and when it is accepted the Jacobian is "
        "evaluated with the new count and the next iteration raises, goes on with one "
        "residual repeated, or the fit ends before it with a result of the new count. "
        "residuals is a list of arrays here. The residual function is the recorded "
        f"sequence of its evaluations. default_rng([{SEED}, 22]).",
    )
    matrix = rng.standard_normal((6, 3))
    target = rng.standard_normal(6)

    def counted(sizes: list[int], parameters: int) -> Residuals:
        calls = 0

        def fun(x: np.ndarray) -> np.ndarray:
            nonlocal calls
            size = sizes[min(calls, len(sizes) - 1)]
            calls += 1
            return np.array(matrix[:size, :parameters] @ x - target[:size], dtype=np.float64)

        return fun

    soft = {"loss": "soft_l1"}
    for sizes, parameters, options in (
        ([1, 2, 3], 2, {}),
        ([2, 3, 2], 2, {}),
        ([2, 2, 3], 2, {}),
        ([2, 1, 2, 2], 2, {}),
        ([2, 1, 1, 2], 2, {}),
        ([3, 1, 3, 1, 3], 3, soft),
        ([0, 1, 0], 2, {}),
        ([0, 2, 0], 2, {}),
        ([0, 1, 1, 0], 2, {"gtol": None, "max_nfev": 5}),
        ([0, 1, 1, 1], 2, {"gtol": None, "max_nfev": 5}),
        ([0, 0, 0, 2], 2, {"gtol": None, "max_nfev": 5}),
        ([0, 0, 0, 1], 2, {"gtol": None, "max_nfev": 5, **soft}),
        ([2, 0, 2], 2, {}),
        ([1, 0, 1], 2, {}),
        ([1, 1, 0], 2, {}),
        ([1, 1, 2], 2, soft),
        ([3, 3, 3, 4], 2, {"max_nfev": 6}),
        ([3, 3, 3, 4, 3], 2, {"max_nfev": 8}),
        ([3, 3, 3, 4, 4, 1], 2, {"max_nfev": 8}),
        ([3, 3, 3, 2, 2], 2, {"max_nfev": 8}),
        ([3, 3, 3, 2, 3, 3], 2, {"max_nfev": 8}),
        ([3, 3, 3, 1, 1], 2, {"max_nfev": 8}),
        ([3, 3, 3, 1, 1], 2, {"max_nfev": 8, "x_scale": "jac"}),
        ([3, 3, 3, 1, 3], 2, {"max_nfev": 8}),
        ([3, 3, 3, 1, 1, 1, 3], 2, {"max_nfev": 8}),
        ([3, 3, 3, 1, 1, 1, 3], 2, {"max_nfev": 30}),
        ([3, 3, 3, 1, 1, 1, 1, 2], 2, {"max_nfev": 9}),
        ([3, 3, 3, 0], 2, {"max_nfev": 8}),
        ([3, 3, 3, 0], 2, {"max_nfev": 8, "gtol": None}),
        ([3, 3, 3, 0, 1, 0], 2, {"max_nfev": 8, "gtol": None}),
        ([3, 3, 3, 4], 2, {"max_nfev": 8, **soft}),
        ([3, 3, 3, 1], 2, {"max_nfev": 8, **soft}),
        ([3, 3, 3, 1, 3], 2, {"max_nfev": 8, **soft}),
        ([3, 3, 3, 0], 2, {"max_nfev": 8, **soft}),
        ([1, 1, 1, 2], 2, {"max_nfev": 8}),
        ([1, 1, 1, 2, 1], 2, {"max_nfev": 8}),
        ([1, 1, 1, 2], 2, {"max_nfev": 8, **soft}),
        ([1, 1, 1, 0], 2, {"max_nfev": 8}),
        ([3, 3, 3, 4], 2, {"max_nfev": 2}),
        ([3, 3, 3, 2], 2, {"ftol": 1e30, "max_nfev": 9}),
        ([3, 3, 3, 1], 2, {"xtol": 1e30, "max_nfev": 9}),
        ([3, 3, 3, 3, 5, 5, 5, 5, 5], 3, {"max_nfev": 9}),
        ([4, 4, 4, 4, 6, 6, 6, 6, 1], 3, {"max_nfev": 12}),
        ([6, 6, 6, 6, 3, 3, 3, 3, 3], 3, {"max_nfev": 3, **soft}),
    ):
        label = ", ".join(str(size) for size in sizes) + f" for {parameters} parameters"
        if options:
            label += ", " + ", ".join(f"{key}={value}" for key, value in options.items())
        _call(
            case,
            _Problem(
                label, counted(sizes, parameters), np.full(parameters, 0.5), -10.0, 10.0, options
            ),
        )
    return case


def _ties_case() -> Case:
    """Return the case of fits whose comparisons are met exactly."""
    case = Case(
        "scipy/optimize/least_squares_ties",
        least_squares,
        "scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), **options) on fits "
        "whose comparisons hold with equality: a step of 0.95 times the radius of the trust "
        "region (x - 1.95 from 1 on [0, inf): the radius is not doubled) next to one of the "
        "whole radius (x - 2: doubled), the same with a second step that the radius 1 cuts "
        "and the radius 2 does not, and ratios of the actual to the predicted reduction "
        "of exactly 0.25 (the radius is kept, ftol is not satisfied) and 0.75 (the radius is "
        "not doubled). The residual function is the recorded sequence of its evaluations.",
    )

    def stepped(after: tuple[float, ...]) -> Residuals:
        def fun(x: np.ndarray) -> np.ndarray:
            if x[0] < 0.5:
                return np.array([2.0 - x[0], 0.0, 0.0, 0.0])
            return np.array(after)

        return fun

    def shifted(offset: float) -> Residuals:
        def fun(x: np.ndarray) -> np.ndarray:
            return np.array([x[0] - offset])

        return fun

    problems = [
        _Problem(
            f"x - {offset}, max_nfev of {limit}",
            shifted(offset),
            np.array([1.0]),
            0.0,
            np.inf,
            {"max_nfev": limit},
        )
        for offset in (1.95, 2.0)
        for limit in (2, 3, 4)
    ]

    def bent(start: float, offset: float) -> Residuals:
        def fun(x: np.ndarray) -> np.ndarray:
            if x[0] < start + 0.9:
                return np.array([x[0] - offset])
            return np.array([-0.15 + 0.1 * (x[0] - (start + 0.95))])

        return fun

    # After the first step the residual asks for a step of 1.5: the radius 1 cuts it, the
    # doubled radius does not, so the next point shows whether the radius was doubled.
    for start, offset, lower in ((0.0, 0.95, -1.0), (1.0, 1.95, 0.0), (0.0, 1.0, -1.0)):
        problems.append(
            _Problem(
                f"x - {offset} from {start}, then a slope of 0.1",
                bent(start, offset),
                np.array([start]),
                lower,
                np.inf,
                {"max_nfev": 4},
            )
        )
    for label, after in (
        ("a ratio of 0.25", (1.5, 1.0, 0.0, 0.0)),
        ("a ratio of 0.75", (1.0, 0.5, 0.5, 0.5)),
    ):
        for limit in (3, 4, 6):
            problems.append(
                _Problem(
                    f"{label}, max_nfev of {limit}",
                    stepped(after),
                    np.array([0.0]),
                    -1.0,
                    np.inf,
                    {"ftol": 0.9, "max_nfev": limit},
                )
            )
    for problem in problems:
        _call(case, problem)
    return case


# --------------------------------------------------------------------------------------
# least_squares: the helpers of scipy.optimize._lsq, as the port has them
# --------------------------------------------------------------------------------------
def minimize_quadratic_1d(
    a: list[float], b: list[float], lb: list[float], ub: list[float], c: list[float]
) -> dict[str, list[float]]:
    """Return ``(t, y)`` of ``scipy.optimize._lsq.common.minimize_quadratic_1d`` for each."""
    # scipy's annotations ask for arrays; trf passes the numbers it gets from them.
    minimize: Any = _lsq_common.minimize_quadratic_1d
    results = [minimize(*arguments) for arguments in zip(a, b, lb, ub, c, strict=True)]
    return {"t": [float(t) for t, _ in results], "y": [float(y) for _, y in results]}


def update_tr_radius(
    delta: list[float],
    actual_reduction: list[float],
    predicted_reduction: list[float],
    step_norm: list[float],
    bound_hit: list[bool],
) -> dict[str, list[float]]:
    """Return ``(Delta, ratio)`` of ``scipy.optimize._lsq.common.update_tr_radius`` for each."""
    results = [
        _lsq_common.update_tr_radius(*arguments)
        for arguments in zip(
            delta, actual_reduction, predicted_reduction, step_norm, bound_hit, strict=True
        )
    ]
    return {
        "delta": [float(radius) for radius, _ in results],
        "ratio": [float(ratio) for _, ratio in results],
    }


def check_termination(
    d_f: list[float],
    f: list[float],
    dx_norm: list[float],
    x_norm: list[float],
    ratio: list[float],
    ftol: list[float],
    xtol: list[float],
) -> list[Optional[int]]:
    """Return the status of ``scipy.optimize._lsq.common.check_termination`` for each."""
    return [
        _lsq_common.check_termination(*arguments)
        for arguments in zip(d_f, f, dx_norm, x_norm, ratio, ftol, xtol, strict=True)
    ]


def solve_lsq_trust_region(
    m: list[int],
    uf: list[np.ndarray],
    s: list[np.ndarray],
    v: list[np.ndarray],
    delta: list[float],
    initial_alpha: list[float],
) -> dict[str, list[Any]]:
    """Return ``(p, alpha)`` of ``scipy.optimize._lsq.common.solve_lsq_trust_region`` for each.

    ``n`` is the length of ``s``. ``Delta`` is passed as a numpy float, as ``trf_bounds``
    has it.
    """
    steps = []
    alphas = []
    with np.errstate(all="ignore"):
        for one_m, one_uf, one_s, one_v, one_delta, alpha in zip(
            m, uf, s, v, delta, initial_alpha, strict=True
        ):
            step, alpha, _ = _lsq_common.solve_lsq_trust_region(
                one_s.size,
                one_m,
                one_uf.copy(),
                one_s.copy(),
                one_v.copy(),
                np.float64(one_delta),
                initial_alpha=alpha,
            )
            steps.append(np.array(step, dtype=np.float64))
            alphas.append(float(alpha))
    return {"p": steps, "alpha": alphas}


def intersect_trust_region(
    x: list[np.ndarray], s: list[np.ndarray], delta: list[float]
) -> list[float]:
    """Return the larger root of ``scipy.optimize._lsq.common.intersect_trust_region`` for each.

    ``Delta`` is passed as a numpy float, as ``trf_bounds`` has it.
    """
    with np.errstate(all="ignore"):
        return [
            float(_lsq_common.intersect_trust_region(one_x, one_s, np.float64(one_delta))[1])
            for one_x, one_s, one_delta in zip(x, s, delta, strict=True)
        ]


def select_step(
    x: list[np.ndarray],
    j_h: list[np.ndarray],
    diag_h: list[np.ndarray],
    g_h: list[np.ndarray],
    p_h: list[np.ndarray],
    d: list[np.ndarray],
    delta: list[float],
    lb: list[np.ndarray],
    ub: list[np.ndarray],
    theta: list[float],
) -> dict[str, list[Any]]:
    """Return ``(step, step_h, predicted_reduction)`` of ``scipy.optimize._lsq.trf.select_step``.

    One result per element. ``p`` is ``d * p_h`` as ``trf_bounds`` computes it, and ``Delta``
    a numpy float.
    """
    steps = []
    steps_h = []
    reductions = []
    with np.errstate(all="ignore"):
        for arguments in zip(x, j_h, diag_h, g_h, p_h, d, delta, lb, ub, theta, strict=True):
            one_x, one_j, one_diag, one_g, one_p_h, one_d, one_delta, low, high, one_theta = (
                arguments
            )
            step, step_h, reduction = _lsq_trf.select_step(
                one_x.copy(),
                one_j.copy(),
                one_diag.copy(),
                one_g.copy(),
                one_d * one_p_h,
                one_p_h.copy(),
                one_d.copy(),
                np.float64(one_delta),
                low,
                high,
                one_theta,
            )
            steps.append(np.array(step, dtype=np.float64))
            steps_h.append(np.array(step_h, dtype=np.float64))
            reductions.append(float(reduction))
    return {"step": steps, "step_h": steps_h, "predicted_reduction": reductions}


def scale_for_robust_loss_function(
    jac: list[np.ndarray], f: list[np.ndarray], rho: list[np.ndarray]
) -> dict[str, list[np.ndarray]]:
    """Return ``(J, f)`` of ``scipy.optimize._lsq.common.scale_for_robust_loss_function``.

    One result per element; scipy changes its arguments, so it gets copies.
    """
    scaled = [
        _lsq_common.scale_for_robust_loss_function(one_jac.copy(), one_f.copy(), one_rho.copy())
        for one_jac, one_f, one_rho in zip(jac, f, rho, strict=True)
    ]
    return {
        "jac": [np.ascontiguousarray(one_jac) for one_jac, _ in scaled],
        "f": [np.array(one_f) for _, one_f in scaled],
    }


def find_active_constraints(
    x: list[np.ndarray], lb: list[np.ndarray], ub: list[np.ndarray], rtol: list[float]
) -> list[list[int]]:
    """Return ``scipy.optimize._lsq.common.find_active_constraints`` for each."""
    return [
        [int(side) for side in _lsq_common.find_active_constraints(*arguments)]
        for arguments in zip(x, lb, ub, rtol, strict=True)
    ]


def make_strictly_feasible(
    x: list[np.ndarray], lb: list[np.ndarray], ub: list[np.ndarray], rstep: list[float]
) -> list[np.ndarray]:
    """Return ``scipy.optimize._lsq.common.make_strictly_feasible`` for each."""
    with np.errstate(all="ignore"):
        return [
            np.array(_lsq_common.make_strictly_feasible(*arguments))
            for arguments in zip(x, lb, ub, rstep, strict=True)
        ]


def _vector(*values: float) -> np.ndarray:
    """Return a vector of floats."""
    return np.array(values, dtype=np.float64)


def _helper_cases() -> list[Case]:
    """Return the cases of the helpers of ``scipy.optimize._lsq``."""
    rng = _rng(23)
    eps = float(np.finfo(float).eps)
    nan, inf = np.nan, np.inf

    quadratic = Case(
        "scipy/optimize/minimize_quadratic_1d",
        minimize_quadratic_1d,
        "scipy.optimize._lsq.common.minimize_quadratic_1d(a, b, lb, ub, c): the minimum of "
        "a t**2 + b t + c on [lb, ub] as (t, y). Sweep 'ties': an extremum on an end of the "
        "interval, equal values at both ends (the first one wins), a of 0, coefficients of "
        "NaN and infinity. Sweep 'random': standard normal coefficients (a fifth with a of "
        f"0) and intervals. default_rng([{SEED}, 23]).",
    )
    ties = [
        (0.0, 1.0, 0.0, 2.0, 0.0),
        (1.0, -2.0, 0.0, 1.0, 0.0),
        (1.0, -1.0, 0.0, 1.0, 0.0),
        (-1.0, 1.0, 0.0, 1.0, 0.0),
        (1.0, 0.0, 0.0, 1.0, 0.0),
        (1.0, 0.0, -1.0, 1.0, 0.5),
        (-1.0, 0.0, -1.0, 1.0, 0.5),
        (-1.0, 0.0, -1.0, 2.0, 0.5),
        (2.0, -2.0, 0.0, 1.0, 0.25),
        (0.0, 0.0, 0.0, 1.0, 1.0),
        (0.0, -1.0, 0.0, 1.0, 1.0),
        (nan, 1.0, 0.0, 1.0, 0.0),
        (1.0, nan, 0.0, 1.0, 0.0),
        (1.0, 1.0, 0.0, 1.0, nan),
        (1.0, -1.0, 0.0, inf, 0.0),
        (1.0, 1.0, -inf, 0.0, 0.0),
        (-1.0, 0.0, -inf, inf, 0.0),
        (0.0, 1.0, 0.0, inf, 0.0),
        (1.0, -inf, 0.0, 1.0, 0.0),
        (inf, 1.0, 0.0, 1.0, 0.0),
    ]
    names: tuple[str, ...] = ("a", "b", "lb", "ub", "c")
    quadratic.sweep("ties", names, *[[row[k] for row in ties] for k in range(5)])
    count = 400
    lower = rng.standard_normal(count)
    quadratic.sweep(
        "random",
        names,
        [float(v) for v in rng.standard_normal(count) * (rng.random(count) > 0.2)],
        [float(v) for v in rng.standard_normal(count)],
        [float(v) for v in lower],
        [float(v) for v in lower + rng.exponential(1.0, count)],
        [float(v) for v in rng.standard_normal(count) * (rng.random(count) > 0.5)],
    )

    radius = Case(
        "scipy/optimize/update_tr_radius",
        update_tr_radius,
        "scipy.optimize._lsq.common.update_tr_radius(Delta, actual_reduction, "
        "predicted_reduction, step_norm, bound_hit) as (Delta, ratio). Sweep 'ties': ratios "
        "of exactly 0.25 and 0.75 with and without a bound hit, a predicted reduction of 0 "
        "(with an actual one of 0 the ratio is 1), negative and NaN reductions. Sweep "
        f"'random'. default_rng([{SEED}, 23]).",
    )
    ties_radius = [
        (1.0, ratio * predicted, predicted, 0.95, hit)
        for ratio in (0.25, 0.75, 0.5, 0.125, 1.0, -1.0)
        for predicted in (1.0, 4.0)
        for hit in (True, False)
    ] + [
        (1.0, 0.0, 0.0, 0.5, True),
        (1.0, -0.0, 0.0, 0.5, True),
        (1.0, 0.0, -0.0, 0.5, False),
        (2.0, 1.0, 0.0, 0.5, True),
        (2.0, -1.0, 0.0, 0.5, True),
        (2.0, 1.0, -1.0, 0.5, True),
        (2.0, 0.0, -1.0, 0.5, True),
        (2.0, nan, 1.0, 0.5, True),
        (2.0, 1.0, nan, 0.5, True),
        (2.0, inf, 1.0, 0.5, True),
        (2.0, 1.0, inf, 0.5, True),
        (2.0, inf, inf, 0.5, True),
    ]
    names = ("delta", "actual_reduction", "predicted_reduction", "step_norm", "bound_hit")
    radius.sweep("ties", names, *[[row[k] for row in ties_radius] for k in range(5)])
    predicted = rng.exponential(1.0, count) * (rng.random(count) > 0.1)
    radius.sweep(
        "random",
        names,
        [float(v) for v in rng.exponential(1.0, count)],
        [float(v) for v in predicted * rng.uniform(-0.5, 1.5, count)],
        [float(v) for v in predicted],
        [float(v) for v in rng.exponential(1.0, count)],
        [bool(v) for v in rng.random(count) > 0.5],
    )

    termination = Case(
        "scipy/optimize/check_termination",
        check_termination,
        "scipy.optimize._lsq.common.check_termination(dF, F, dx_norm, x_norm, ratio, ftol, "
        "xtol): 2 for ftol, 3 for xtol, 4 for both, None. Sweep 'ties': a ratio of exactly "
        "0.25, dF equal to ftol * F, dx_norm equal to xtol * (xtol + x_norm), NaN. Sweep "
        f"'random'. default_rng([{SEED}, 23]).",
    )
    ties_termination = [
        (0.25, 1.0, 1.0, 1.0, 0.25, 0.5, 0.1),
        (0.75, 1.0, 1.0, 1.0, 0.75, 0.5, 0.1),
        (0.25, 1.0, 1.0, 1.0, 0.5, 0.5, 0.1),
        (0.5, 1.0, 1.0, 1.0, 0.5, 0.5, 0.1),
        (0.25, 1.0, 0.75, 1.0, 0.5, 0.5, 0.5),
        (0.25, 1.0, 0.5, 1.0, 0.5, 0.5, 0.5),
        (0.25, 1.0, 0.5, 1.0, 0.25, 0.5, 0.5),
        (0.5, 1.0, 0.75, 1.0, 0.5, 0.5, 0.5),
        (0.5, 1.0, 0.5, 1.0, 0.5, 0.5, 0.5),
        (-1.0, 1.0, 1.0, 1.0, 0.5, 0.5, 0.1),
        (0.0, 0.0, 0.0, 0.0, 1.0, 0.5, 0.5),
        (nan, 1.0, 1.0, 1.0, 0.5, 0.5, 0.1),
        (0.25, 1.0, nan, 1.0, 0.5, 0.5, 0.1),
        (0.25, 1.0, 1.0, 1.0, nan, 0.5, 0.1),
        (0.25, 1.0, 0.5, 1.0, 0.5, 0.0, 0.0),
    ]
    names = ("d_f", "f", "dx_norm", "x_norm", "ratio", "ftol", "xtol")
    termination.sweep("ties", names, *[[row[k] for row in ties_termination] for k in range(7)])
    termination.sweep(
        "random",
        names,
        [float(v) for v in rng.standard_normal(count) * 0.1],
        [float(v) for v in rng.exponential(1.0, count)],
        [float(v) for v in rng.exponential(0.1, count)],
        [float(v) for v in rng.exponential(1.0, count)],
        [float(v) for v in rng.uniform(-0.5, 1.5, count)],
        [float(v) for v in rng.choice([0.0, 0.1, 0.5], count)],
        [float(v) for v in rng.choice([0.0, 0.1, 0.5], count)],
    )

    trust = Case(
        "scipy/optimize/solve_lsq_trust_region",
        solve_lsq_trust_region,
        "scipy.optimize._lsq.common.solve_lsq_trust_region(n, m, uf, s, V, Delta, "
        "initial_alpha) as (p, alpha), with n the length of s. Sweep 'ties': a Gauss-Newton "
        "step of exactly the radius (taken, alpha 0) with several initial alpha, a smallest "
        "singular value equal to the rank threshold EPS * m * s[0] (not of full rank), an "
        "initial alpha equal to its lower or upper limit (kept), phi of exactly 0, |phi| "
        "equal to 0.01 * Delta (the iteration goes on: [330, 40] over [3, 1] with a radius "
        "of 100), a radius of 0, one parameter (V.dot is a plain product: a quotient of "
        "-0.0), fewer residuals than parameters. Sweep 'random': 1 to 6 parameters, "
        "singular values over six decades (a quarter with a last one below the threshold), "
        "orthogonal V, radii from far inside to far outside of the Gauss-Newton step and "
        f"equal to its norm. default_rng([{SEED}, 23]).",
    )
    identity = np.eye(2)
    ties_trust: list[tuple[int, np.ndarray, np.ndarray, np.ndarray, float, float]] = [
        (1, _vector(1.0), _vector(1.0), np.eye(1), 1.0, 0.0),
        (1, _vector(1.0), _vector(1.0), np.eye(1), 1.0, 1.0),
        (1, _vector(1.0), _vector(1.0), np.eye(1), 1.0, 2.0),
        (1, _vector(1.0), _vector(1.0), np.eye(1), 1.0, 1.02),
        (1, _vector(1.0), _vector(1.0), np.eye(1), 1.0, 0.01),
        (1, _vector(2.0), _vector(1.0), np.eye(1), 1.0, 1.0),
        (1, _vector(2.0), _vector(1.0), np.eye(1), 1.0, 0.5),
        (1, _vector(2.0), _vector(1.0), np.eye(1), 1.0, 2.0),
        (1, _vector(1.0), _vector(1.0), np.eye(1), 0.5, 0.5),
        (1, _vector(1.0), _vector(1.0), np.eye(1), 0.5, 2.0),
        (1, _vector(2.0), _vector(2.0), np.eye(1), 0.5, 2.0),
        (1, _vector(1.0), _vector(0.5), np.eye(1), 1.0, 0.5),
        (1, _vector(202.0), _vector(1.0), np.eye(1), 100.0, 1.0),
        (1, _vector(198.0), _vector(1.0), np.eye(1), 100.0, 1.0),
        (2, _vector(330.0, 40.0), _vector(3.0, 1.0), identity, 100.0, 1.0),
        (2, _vector(40.0, 330.0), _vector(3.0, 1.0), identity[::-1].copy(), 100.0, 1.0),
        (2, _vector(1.0, 1.0), _vector(1.0, 2.0 * eps), identity, 1.0, 0.0),
        (4, _vector(-1.0, 2.0), _vector(0.5, 2.0 * eps), identity, 4503599627370496.0, 2.0),
        (4, _vector(1.0, 0.5), _vector(1.0, 4.0 * eps), identity, 1.0, 2.0),
        (2, _vector(3.0, 1.0), _vector(2.0 * eps, 2.0 * eps), identity, 0.5, 0.5),
        (4, _vector(0.0, 3.0), _vector(2.0 * eps, 2.0 * eps), -identity, 1.0, 0.0),
        (4, _vector(2.0, 3.0), _vector(2.0 * eps, 2.0 * eps), -identity, 0.5, 0.5),
        (1, _vector(1.0), _vector(1.0), np.eye(1), 0.0, 0.0),
        (1, _vector(1.0), _vector(1.0), np.eye(1), 0.0, 1.0),
        (1, _vector(0.0), _vector(1.0), np.eye(1), 0.0, 1.0),
        (1, _vector(-0.0), _vector(1.0), np.eye(1), 1.0, 0.0),
        (1, _vector(0.0), _vector(1.0), -np.eye(1), 1.0, 0.0),
        (1, _vector(0.0), _vector(0.0), np.eye(1), 1.0, 0.0),
        (0, _vector(1.0), _vector(1.0), np.eye(1), 0.25, 0.0),
        (1, _vector(1.0, 2.0), _vector(2.0, 1.0), identity, 0.25, 0.0),
        (1, _vector(1.0, 2.0), _vector(2.0, 1.0), identity, 0.25, 1.0),
    ]
    names = ("m", "uf", "s", "v", "delta", "initial_alpha")
    trust.sweep("ties", names, *[[row[k] for row in ties_trust] for k in range(6)])
    random_trust = []
    for index in range(300):
        n = int(rng.integers(1, 7))
        singular = np.sort(np.exp(rng.uniform(-7.0, 7.0, n)))[::-1].copy()
        m = n + int(rng.integers(0, 4)) if index % 7 else max(0, n - 1)
        if index % 4 == 0:
            singular[-1] = singular[0] * eps * m * float(rng.choice([0.5, 1.0, 2.0]))
        uf = rng.standard_normal(n)
        v = np.ascontiguousarray(np.linalg.qr(rng.standard_normal((n, n)))[0])
        newton = float(np.linalg.norm(v.dot(uf / singular)))
        delta = newton * float(rng.choice([1.0, 1e-3, 0.3, 0.9, 1.1, 5.0, 1e-8]))
        alpha = float(rng.choice([0.0, 0.0, float(np.exp(rng.uniform(-9.0, 3.0)))]))
        random_trust.append((m, uf, singular, v, delta, alpha))
    trust.sweep("random", names, *[[row[k] for row in random_trust] for k in range(6)])

    intersect = Case(
        "scipy/optimize/intersect_trust_region",
        intersect_trust_region,
        "scipy.optimize._lsq.common.intersect_trust_region(x, s, Delta): the larger t with "
        "|x + t s| = Delta. Sweep 'ties': x on the boundary of the trust region (a root of "
        "-0.0), a product x.s of 0 with either sign (one element times one element is a "
        "plain product in numpy, so an underflow keeps its sign and the two roots change "
        "places), roots of NaN and of infinity. Sweep 'random'. Four calls raise ValueError "
        "with one of two messages: '`s` is zero.' for s of zeros (also with x outside, which "
        "is checked later) and for s whose square underflows to zero, '`x` is not within the "
        f"trust region.' for x outside of it. default_rng([{SEED}, 23]).",
    )
    ties_intersect = [
        (_vector(1.0), _vector(1.0), 1.0),
        (_vector(-1.0), _vector(1.0), 1.0),
        (_vector(0.0, 1.0), _vector(1.0, 0.0), 1.0),
        (_vector(0.0), _vector(1.0), 1.0),
        (_vector(-0.0), _vector(1.0), 1.0),
        (_vector(0.0), _vector(-1.0), 0.0),
        (_vector(1e-200), _vector(-1e-150), 1.0),
        (_vector(1e-200), _vector(1e-150), 1.0),
        (_vector(-1e-200), _vector(1e-150), 1.0),
        (_vector(1e-200), _vector(-1e-150), 1e-100),
        (_vector(1e-200), _vector(1e-150), 1e-100),
        (_vector(1e-200, 0.0), _vector(-1e-150, 0.0), 1.0),
        (_vector(1e-170), _vector(-1e-140), 3e-10),
        (_vector(0.5), _vector(-0.25), 1.0),
        (_vector(0.5), _vector(0.25), inf),
        (_vector(0.5), _vector(inf), 1.0),
        (_vector(0.5, 0.5), _vector(1.0, -1.0), 1.0),
    ]
    names = ("x", "s", "delta")
    intersect.sweep("ties", names, *[[row[k] for row in ties_intersect] for k in range(3)])
    random_intersect = []
    for _ in range(300):
        n = int(rng.integers(1, 6))
        point = rng.standard_normal(n)
        random_intersect.append(
            (
                point,
                rng.standard_normal(n) * float(np.exp(rng.uniform(-5.0, 5.0))),
                float(np.linalg.norm(point)) * float(rng.choice([1.0, 1.0 + 1e-15, 1.5, 30.0])),
            )
        )
    random_intersect = [
        row for row in random_intersect if float(np.dot(row[0], row[0])) - row[2] ** 2 <= 0.0
    ]
    intersect.sweep("random", names, *[[row[k] for row in random_intersect] for k in range(3)])
    intersect.call("s of zeros", [_vector(1.0)], [_vector(0.0)], [1.0])
    intersect.call("s of zeros and x outside", [_vector(2.0, 0.0)], [_vector(0.0, -0.0)], [1.0])
    intersect.call("x outside of the trust region", [_vector(2.0)], [_vector(1.0)], [1.0])
    intersect.call("s that underflows to zero", [_vector(0.5)], [_vector(1e-200)], [1.0])

    step = Case(
        "scipy/optimize/select_step",
        select_step,
        "scipy.optimize._lsq.trf.select_step(x, J_h, diag_h, g_h, p, p_h, d, Delta, lb, ub, "
        "theta) with p = d * p_h, as (step, step_h, predicted_reduction): the best of the "
        "step of the trust region shortened to the bounds, its reflection and the step "
        "against the gradient. Sweep 'ties': inputs of halves and quarters with bounds of "
        "-1 and 1 on which a comparison holds with equality and decides the result: the "
        "lower and upper limit of the reflected stride coincide (the reflection is still "
        "tried), the distance to the bound equals the one to the trust region (the latter "
        "is taken, without theta), and two of the three candidates have the same value (the "
        "step against the gradient wins a tie, the reflection never does). Sweep 'random': "
        "1 to 5 parameters with steps that leave the bounds in one or several of them. "
        f"default_rng([{SEED}, 23]).",
    )
    low1, high1 = _vector(-1.0), _vector(1.0)
    low2, high2 = _vector(-1.0, -1.0), _vector(1.0, 1.0)
    ties_step: list[tuple[Any, ...]] = [
        # (x, J_h, diag_h, g_h, p_h, d, Delta, lb, ub, theta)
        (
            _vector(0.0),
            np.zeros((1, 1)),
            _vector(0.0),
            _vector(1.0),
            _vector(2.0),
            _vector(1.0),
            2.0,
            low1,
            high1,
            0.5,
        ),
        (
            _vector(0.0),
            np.zeros((1, 1)),
            _vector(0.0),
            _vector(1.0),
            _vector(2.0),
            _vector(1.0),
            1.0,
            low1,
            high1,
            0.5,
        ),
        (
            _vector(0.0),
            np.zeros((1, 1)),
            _vector(0.0),
            _vector(1.0),
            _vector(2.0),
            _vector(1.0),
            1.0,
            low1,
            high1,
            1.0,
        ),
        (
            _vector(0.0),
            np.zeros((1, 1)),
            _vector(0.0),
            _vector(1.0),
            _vector(2.0),
            _vector(1.0),
            1.5,
            low1,
            high1,
            0.5,
        ),
        (
            _vector(0.0),
            np.zeros((1, 1)),
            _vector(0.0),
            _vector(-1.0),
            _vector(4.0),
            _vector(1.0),
            1.0,
            low1,
            high1,
            0.5,
        ),
        (
            _vector(0.0),
            np.zeros((1, 1)),
            _vector(0.0),
            _vector(-1.0),
            _vector(2.0),
            _vector(1.0),
            1.0,
            low1,
            high1,
            1.0,
        ),
        (
            _vector(0.0),
            np.zeros((1, 1)),
            _vector(0.0),
            _vector(-1.0),
            _vector(-4.0),
            _vector(1.0),
            1.0,
            low1,
            high1,
            0.5,
        ),
        (
            _vector(0.0),
            np.zeros((1, 1)),
            _vector(0.0),
            _vector(-1.0),
            _vector(-4.0),
            _vector(1.0),
            1.0,
            low1,
            high1,
            0.75,
        ),
        (
            _vector(0.0),
            np.zeros((1, 1)),
            _vector(0.0),
            _vector(-1.0),
            _vector(-4.0),
            _vector(0.5),
            2.0,
            low1,
            high1,
            0.5,
        ),
        (
            _vector(0.0),
            np.array([[0.5]]),
            _vector(1.0),
            _vector(-1.0),
            _vector(3.0),
            _vector(0.5),
            2.0,
            low1,
            high1,
            0.5,
        ),
        (
            _vector(0.0),
            np.array([[0.5]]),
            _vector(1.0),
            _vector(-1.0),
            _vector(3.0),
            _vector(0.5),
            2.0,
            low1,
            high1,
            1.0,
        ),
        (
            _vector(0.0),
            np.array([[0.5]]),
            _vector(1.0),
            _vector(-1.0),
            _vector(3.0),
            _vector(0.5),
            2.0,
            low1,
            high1,
            0.75,
        ),
        (
            _vector(0.5, 0.0),
            np.array([[0.0, 1.0], [0.5, -1.0]]),
            _vector(0.0, 1.0),
            _vector(0.5, 0.5),
            _vector(-2.0, 4.0),
            _vector(1.0, 1.0),
            2.0,
            low2,
            high2,
            0.5,
        ),
        (
            _vector(0.5, -0.5),
            np.array([[0.5, 0.0], [-1.0, 0.5]]),
            _vector(0.0, 0.0),
            _vector(0.5, -1.0),
            _vector(4.0, 4.0),
            _vector(0.5, 0.5),
            4.0,
            low2,
            high2,
            0.5,
        ),
        (
            _vector(-0.5, -0.5),
            np.array([[0.0, 0.0], [1.0, 0.0]]),
            _vector(0.0, 0.0),
            _vector(-2.0, 0.5),
            _vector(2.0, -4.0),
            _vector(1.0, 0.5),
            2.0,
            low2,
            high2,
            0.5,
        ),
        (
            _vector(0.0, 0.0),
            np.array([[0.0, 0.5]]),
            _vector(0.0, 1.0),
            _vector(0.5, 1.0),
            _vector(-2.0, -2.0),
            _vector(1.0, 1.0),
            2.0,
            low2,
            high2,
            0.75,
        ),
        (
            _vector(0.0, 0.5),
            np.array([[0.0, -1.0], [1.0, -1.0]]),
            _vector(0.0, 1.0),
            _vector(-1.0, -2.0),
            _vector(2.0, 2.0),
            _vector(1.0, 0.5),
            4.0,
            low2,
            high2,
            0.75,
        ),
        (
            _vector(-0.5, 0.0),
            np.array([[0.5, 1.0], [0.0, 0.0]]),
            _vector(0.0, 0.0),
            _vector(1.0, 0.5),
            _vector(-2.0, 0.0),
            _vector(0.5, 0.5),
            1.0,
            low2,
            high2,
            1.0,
        ),
        (
            _vector(-0.5, 0.5),
            np.array([[0.0, 1.0], [-1.0, 0.5]]),
            _vector(1.0, 0.0),
            _vector(0.5, -1.0),
            _vector(-1.0, 1.0),
            _vector(0.5, 1.0),
            4.0,
            low2,
            high2,
            0.5,
        ),
        (
            _vector(-0.5, -0.5),
            np.array([[-1.0, -1.0]]),
            _vector(1.0, 0.0),
            _vector(-1.0, 0.5),
            _vector(2.0, -2.0),
            _vector(0.5, 0.5),
            4.0,
            low2,
            high2,
            0.5,
        ),
        (
            _vector(0.5, -0.5),
            np.array([[-1.0, 1.0], [1.0, 0.0]]),
            _vector(0.0, 0.0),
            _vector(1.0, 0.5),
            _vector(-4.0, -4.0),
            _vector(0.5, 0.5),
            2.0,
            low2,
            high2,
            0.5,
        ),
    ]
    names = ("x", "j_h", "diag_h", "g_h", "p_h", "d", "delta", "lb", "ub", "theta")
    step.sweep("ties", names, *[[row[k] for row in ties_step] for k in range(10)])
    random_step: list[tuple[Any, ...]] = []
    while len(random_step) < 300:
        n = int(rng.integers(1, 6))
        m = int(rng.integers(1, 8))
        low = -rng.exponential(1.0, n)
        high = rng.exponential(1.0, n)
        point = low + (high - low) * rng.uniform(0.02, 0.98, n)
        scale = np.exp(rng.uniform(-1.0, 1.0, n))
        jacobian = rng.standard_normal((m, n))
        gradient = rng.standard_normal(n)
        step_h = rng.standard_normal(n) * float(np.exp(rng.uniform(-2.0, 2.0)))
        radius_h = float(np.linalg.norm(step_h)) * float(rng.choice([1.0, 1.0, 1.5]))
        random_step.append(
            (
                point,
                jacobian,
                np.abs(gradient) * rng.choice([0.0, 1.0], n) * scale,
                scale * gradient,
                step_h,
                scale,
                radius_h,
                low,
                high,
                float(rng.choice([0.995, 0.999, 1.0, 0.5])),
            )
        )
    step.sweep("random", names, *[[row[k] for row in random_step] for k in range(10)])

    robust = Case(
        "scipy/optimize/scale_for_robust_loss_function",
        scale_for_robust_loss_function,
        "scipy.optimize._lsq.common.scale_for_robust_loss_function(J, f, rho) as (J, f): "
        "the Jacobian and the residuals scaled for a loss. Sweep 'ties': a scale of exactly "
        "EPS, below it, of 0 and negative (EPS is taken). Sweep 'random': rho of soft_l1 for "
        f"random residuals and of random values. default_rng([{SEED}, 23]).",
    )
    ties_robust = []
    for first, second, residual in (
        (eps, 0.0, 0.0),
        (eps, 0.0, 3.0),
        (eps / 2.0, 0.0, 3.0),
        (2.0 * eps, 0.0, 3.0),
        (0.0, 0.0, 3.0),
        (1.0, -0.5, 1.0),
        (1.0, -1.0, 1.0),
        (0.5, -0.25 * (1.0 - 2.0 * eps), 1.0),
        (1.0, 0.0, -0.0),
    ):
        ties_robust.append(
            (
                np.array([[1.0, -2.0]]),
                _vector(residual),
                np.array([[0.0], [first], [second]]),
            )
        )
    names = ("jac", "f", "rho")
    robust.sweep("ties", names, *[[row[k] for row in ties_robust] for k in range(3)])
    random_robust = []
    for index in range(60):
        m = int(rng.integers(1, 9))
        n = int(rng.integers(1, 5))
        residuals = rng.standard_normal(m) * float(np.exp(rng.uniform(-3.0, 6.0)))
        if index % 2:
            t = 1.0 + residuals**2
            rho = np.array([2.0 * (t**0.5 - 1.0), t**-0.5, -0.5 * t**-1.5])
        else:
            rho = rng.standard_normal((3, m))
        random_robust.append((rng.standard_normal((m, n)), residuals, rho))
    robust.sweep("random", names, *[[row[k] for row in random_robust] for k in range(3)])

    active = Case(
        "scipy/optimize/find_active_constraints",
        find_active_constraints,
        "scipy.optimize._lsq.common.find_active_constraints(x, lb, ub, rtol): -1 on the "
        "lower bound, 1 on the upper one, 0 else. Sweep 'ties': rtol of 0 (values on, below "
        "and above the bounds, equal bounds: the upper one wins), a distance equal to the "
        "threshold rtol * max(1, |bound|) and equal to the distance to the other bound "
        "(both are on the bound then, and the upper one wins), infinite bounds, NaN. Sweep "
        f"'random'. default_rng([{SEED}, 23]).",
    )
    ties_active = [
        (_vector(0.0, 1.0, 0.5, -1.0, 2.0), np.zeros(5), np.ones(5), 0.0),
        (_vector(1.0, 0.0, 2.0), np.ones(3), np.ones(3), 0.0),
        (_vector(0.25, 0.75, 0.5, 0.125, 0.875), np.zeros(5), np.ones(5), 0.25),
        (_vector(0.5, 0.5, 0.5), np.zeros(3), np.ones(3), 0.5),
        (_vector(0.5, 0.25, 0.75), np.zeros(3), np.ones(3), 1.0),
        (_vector(4.0, 8.0, 6.0, 5.0, 7.0), np.full(5, 4.0), np.full(5, 8.0), 0.25),
        (_vector(-8.0, -4.0, -6.0, -7.0, -5.0), np.full(5, -8.0), np.full(5, -4.0), 0.125),
        (
            _vector(0.0, 0.0, 1e-10, -1e-10),
            _vector(-inf, 0.0, 0.0, -1e-10),
            _vector(0.0, inf, inf, 0.0),
            1e-10,
        ),
        (_vector(0.0, 0.0), _vector(-inf, -inf), _vector(inf, inf), 1e-10),
        (_vector(nan, nan), _vector(0.0, 0.0), _vector(1.0, 1.0), 1e-10),
        (_vector(nan, 0.5), _vector(0.0, 0.0), _vector(1.0, 1.0), 0.0),
        (_vector(0.0, 1e-10), _vector(0.0, 0.0), _vector(1e-10, 1e-10), 1e-10),
        (_vector(0.0, -1e-10), _vector(-1e-10, -1e-10), _vector(0.0, 0.0), 1e-10),
    ]
    names = ("x", "lb", "ub", "rtol")
    active.sweep("ties", names, *[[row[k] for row in ties_active] for k in range(4)])
    random_bounds = []
    for _ in range(120):
        n = int(rng.integers(1, 8))
        low = rng.standard_normal(n) * float(np.exp(rng.uniform(-2.0, 6.0)))
        high = low + rng.exponential(1.0, n) * float(np.exp(rng.uniform(-12.0, 2.0)))
        rtol = float(rng.choice([0.0, 1e-10, 1e-8, 1e-3, 0.3]))
        where = rng.choice([0.0, 1.0, 0.5, 1e-11, 1.0 - 1e-11, 1e-4, 0.3, 0.7], n)
        random_bounds.append((low + (high - low) * where, low, high, rtol))
    active.sweep("random", names, *[[row[k] for row in random_bounds] for k in range(4)])

    feasible = Case(
        "scipy/optimize/make_strictly_feasible",
        make_strictly_feasible,
        "scipy.optimize._lsq.common.make_strictly_feasible(x, lb, ub, rstep): values on a "
        "bound moved inside by rstep * max(1, |bound|), or to the next float for rstep of "
        "0, and to the middle of bounds that are too near. Sweep 'ties': a moved value that "
        "lies exactly on the other bound (kept), bounds one float apart, equal bounds of "
        "1e308 (np.nextafter of equal numbers stays; a step beyond would give a middle of "
        "infinity) with a value on them and below them, a middle that overflows. Sweep "
        f"'random'. default_rng([{SEED}, 23]).",
    )
    huge = 1e308
    above = float(np.nextafter(huge, inf))
    ties_feasible = [
        (_vector(0.0, 1e-10), _vector(0.0, 0.0), _vector(1e-10, 1e-10), 1e-10),
        (_vector(0.0, -1e-10), _vector(-1e-10, -1e-10), _vector(0.0, 0.0), 1e-10),
        (_vector(0.0, 5e-11), _vector(0.0, 0.0), _vector(5e-11, 5e-11), 1e-10),
        (
            _vector(1.0, above),
            _vector(1.0, huge),
            _vector(float(np.nextafter(1.0, 2.0)), above),
            0.0,
        ),
        (_vector(huge, huge), _vector(huge, huge), _vector(above, above), 1e-10),
        (_vector(huge), _vector(huge), _vector(huge), 0.0),
        (_vector(-huge), _vector(-huge), _vector(-huge), 0.0),
        (_vector(1e307), _vector(huge), _vector(huge), 0.0),
        (_vector(-1e307), _vector(-huge), _vector(-huge), 0.0),
        (_vector(0.0, 1.0, 0.5), np.zeros(3), np.ones(3), 0.0),
        (_vector(0.0, 1.0, 0.5), np.zeros(3), np.ones(3), 0.25),
        (_vector(0.0, 1.0, 0.5), np.zeros(3), np.ones(3), 1.0),
        (_vector(0.0, 1.0, 0.5), np.zeros(3), np.ones(3), 2.0),
        (_vector(nan, 0.0), _vector(0.0, -inf), _vector(1.0, inf), 1e-10),
    ]
    names = ("x", "lb", "ub", "rstep")
    feasible.sweep("ties", names, *[[row[k] for row in ties_feasible] for k in range(4)])
    feasible.sweep(
        "random",
        names,
        [row[0] for row in random_bounds],
        [row[1] for row in random_bounds],
        [row[2] for row in random_bounds],
        [float(rng.choice([0.0, 1e-10, 1e-3])) for _ in random_bounds],
    )
    return [quadratic, radius, termination, trust, intersect, step, robust, active, feasible]


def _nan_lu_matrices(rng: np.random.Generator) -> list[np.ndarray]:
    """Return matrices with NaN in a column of the pivot search of ``dgetrf``.

    ``idamax`` of OpenBLAS keeps or drops a NaN by its place, by the number of elements
    and, from nine elements on, by whether the column starts on a multiple of 16 bytes.
    """
    matrices = [np.array([[1.0, 0.0, 0.0], [np.nan, 1.0, 0.0], [3.0, 0.0, 1.0]])]
    for n in range(1, MAX_ORDER + 1):
        for row in sorted({0, 1, n - 1} & set(range(n))):
            counted = np.eye(n)
            counted[:, 0] = np.arange(1.0, n + 1)
            counted[row, 0] = np.nan
            matrices.append(counted)
        for rounded in (False, False, True):
            matrix = _matrix(rng, n, n)
            if rounded:  # pivots of equal size next to NaN
                matrix = np.round(matrix)
            count = int(rng.integers(1, 4))
            matrix[rng.integers(0, n, count), rng.integers(0, n, count)] = np.nan
            if rounded and n > 1:
                matrix[int(rng.integers(n)), int(rng.integers(n))] = np.inf
            matrices.append(matrix)
    return matrices


def _least_squares_cases() -> list[Case]:
    """Return the cases of ``scipy.optimize.least_squares`` and of its helpers."""
    return [
        _fit_room_model_case(),
        _termination_case(_rng(13)),
        _bounds_case(_rng(14)),
        _loss_and_scale_case(_rng(15)),
        _shapes_case(_rng(16)),
        _nonfinite_case(_rng(17)),
        _errors_case(_rng(18)),
        _random_case(_rng(19)),
        _one_residual_case(_rng(20)),
        _tight_bounds_case(),
        _f_scale_case(_rng(21)),
        _residual_counts_case(_rng(22)),
        _ties_case(),
        *_helper_cases(),
    ]


def _special_lu_matrices(rng: np.random.Generator) -> list[np.ndarray]:
    """Return matrices for the branches of the pivot search of ``dgetrf``."""
    matrices: list[np.ndarray] = []
    for n in (2, 3, 4, 5, 8, 9):
        zero_column = _matrix(rng, n, n)
        zero_column[:, n // 2] = 0.0
        equal_rows = _matrix(rng, n, n)
        equal_rows[n - 1] = equal_rows[0]
        zero_pivot = _matrix(rng, n, n)
        zero_pivot[:, 0] = 0.0
        ties = _matrix(rng, n, n)
        ties[:, 0] = np.where(np.arange(n) % 2 == 0, 1.5, -1.5)
        tiny = _matrix(rng, n, n)
        tiny[:, 0] = rng.uniform(1.0, 2.0, n) * 1e-310
        tiny_pivot_only = _matrix(rng, n, n)
        tiny_pivot_only[:, 0] *= 3e-308
        matrices += [
            zero_column,
            equal_rows,
            zero_pivot,
            ties,
            tiny,
            tiny_pivot_only,
            np.zeros((n, n)),
            np.eye(n)[::-1].copy(),
        ]
        # An infinite pivot in the last column but one: the element below becomes zero and
        # nothing becomes NaN.
        for value in (np.inf, -np.inf):
            for row in (n - 2, n - 1):
                infinite = _matrix(rng, n, n)
                infinite[row, n - 2] = value
                matrices.append(infinite)
    return matrices


# --------------------------------------------------------------------------------------
# expm: the recorded functions
# --------------------------------------------------------------------------------------
def expm_each(matrices: list[np.ndarray]) -> list[np.ndarray]:
    """Return ``scipy.linalg.expm`` of each matrix."""
    return [scipy.linalg.expm(matrix) for matrix in matrices]


def pick_pade_structure(matrices: list[np.ndarray]) -> dict[str, list[int]]:
    """Return the Padé order and the number of squarings ``expm`` chooses for each matrix.

    Calls ``scipy.linalg._matfuncs_expm.pick_pade_structure`` the way ``expm`` does.
    """
    order, squarings = [], []
    for matrix in matrices:
        n = matrix.shape[0]
        am = np.zeros((5, n, n))
        am[0] = matrix
        one_order, one_squarings = _pick_pade_structure(am)
        order.append(int(one_order))
        squarings.append(int(one_squarings))
    return {"order": order, "squarings": squarings}


@contextmanager
def _captured_expm() -> Iterator[list[np.ndarray]]:
    """Collect the matrices the reference passes to ``scipy.linalg.expm``.

    The reference imports ``expm`` inside its functions, so a patch of the attribute of
    ``scipy.linalg`` reaches it.
    """
    captured: list[np.ndarray] = []
    original = scipy.linalg.expm

    def recording(matrix: np.ndarray) -> np.ndarray:
        captured.append(np.array(matrix, dtype=np.float64))
        return original(matrix)

    with patch.object(scipy.linalg, "expm", recording):
        yield captured


# --------------------------------------------------------------------------------------
# expm: the inputs of the reference
# --------------------------------------------------------------------------------------
def _building(
    loss: float = 0.12, exchange: float = 0.6, ratio: float = 4.0, gain: float = 1.8
) -> ThermalBuildingRC2Parameters:
    """Return a building model, by default that of ``tests/test_thermaldistribution.py``."""
    return ThermalBuildingRC2Parameters(
        room_loss_per_hour=loss,
        room_mass_exchange_per_hour=exchange,
        mass_capacity_ratio=ratio,
        heat_gain_kelvin_per_kwh=gain,
    )


def _bounds(lower: float = -20.0, upper: float = 90.0) -> dict[str, float]:
    """Return temperature bounds of a distribution node."""
    return {"min_temperature_c": lower, "max_temperature_c": upper}


def _air(**updates: Any) -> thermaldistribution.AirDistributionSettings:
    """Return the air distribution of ``tests/test_thermaldistribution.py`` with updates."""
    values: dict[str, Any] = {
        "air_capacity_j_per_k": 180_000.0,
        "air_temperature_bounds": _bounds(),
        "fan_levels": [
            {"level_id": "low", "conductance_w_per_k": 80.0},
            {
                "level_id": "high",
                "conductance_w_per_k": 320.0,
                "electric_power_w": 45.0,
                "electricity_included_in_cop": False,
            },
        ],
        "default_fan_level_id": "low",
    }
    return thermaldistribution.AirDistributionSettings.model_validate({**values, **updates})


def _water(**updates: Any) -> thermaldistribution.WaterDistributionSettings:
    """Return the water distribution of ``tests/test_thermaldistribution.py`` with updates."""
    values: dict[str, Any] = {
        "emitter_type": "underfloor",
        "water_capacity_j_per_k": 100_000.0,
        "emitter_capacity_j_per_k": 4_000_000.0,
        "water_to_emitter_conductance_w_per_k": 300.0,
        "emitter_to_room_conductance_w_per_k": 120.0,
        "water_temperature_bounds": _bounds(0.0, 70.0),
        "emitter_temperature_bounds": _bounds(0.0, 50.0),
        "source_mass_flow_kg_per_s": 0.1,
        "fluid_specific_heat_j_per_kg_k": 4200.0,
    }
    return thermaldistribution.WaterDistributionSettings.model_validate({**values, **updates})


def _buffer(**updates: Any) -> dict[str, Any]:
    """Return the settings of a water buffer."""
    values: dict[str, Any] = {
        "capacity_j_per_k": 800_000.0,
        "temperature_bounds": _bounds(0.0, 90.0),
        "transfer_conductance_w_per_k": 400.0,
    }
    return {**values, **updates}


def _distributions(rng: np.random.Generator) -> list[tuple[Any, Any, str | float | None]]:
    """Return buildings, distributions and flow or fan signals: fixed ones, then random ones.

    The distributions have 2 (direct), 3 (air), 4 (water) and 5 (water with buffer) nodes.
    """
    direct = thermaldistribution.DirectDistributionSettings()
    setups: list[tuple[Any, Any, str | float | None]] = [
        (_building(), direct, None),
        (_building(), _air(), None),
        (_building(), _air(), "high"),
        (_building(), _water(), None),
        (_building(), _water(), 0.2),
        (_building(), _water(buffer=_buffer()), None),
    ]
    for _ in range(12):
        building = _building(
            loss=float(rng.uniform(0.02, 0.6)),
            exchange=float(rng.uniform(0.05, 3.0)),
            ratio=float(rng.uniform(0.5, 30.0)),
            gain=float(rng.uniform(0.2, 8.0)),
        )
        air = _air(
            air_capacity_j_per_k=float(rng.uniform(2e4, 5e5)),
            fan_levels=[
                {"level_id": "low", "conductance_w_per_k": float(rng.uniform(10.0, 150.0))},
                {"level_id": "high", "conductance_w_per_k": float(rng.uniform(150.0, 900.0))},
            ],
        )
        water = {
            "water_capacity_j_per_k": float(rng.uniform(2e4, 4e5)),
            "emitter_capacity_j_per_k": float(rng.uniform(1e5, 2e7)),
            "water_to_emitter_conductance_w_per_k": float(rng.uniform(50.0, 2000.0)),
            "emitter_to_room_conductance_w_per_k": float(rng.uniform(20.0, 600.0)),
        }
        buffer = _buffer(
            capacity_j_per_k=float(rng.uniform(1e5, 4e6)),
            transfer_conductance_w_per_k=float(rng.uniform(50.0, 3000.0)),
        )
        setups += [
            (building, direct, None),
            (building, air, "low"),
            (building, air, "high"),
            (building, _water(**water), None),
            (building, _water(**water, buffer=buffer), None),
        ]
    return setups


def _room_models(rng: np.random.Generator) -> list[ThermalRC2Parameters]:
    """Return the room model of ``tests/conftest.py`` and random room models."""
    models = [(0.12, 0.6, 4.0, 1.8)] + [
        (
            float(rng.uniform(0.01, 0.8)),
            float(rng.uniform(0.02, 4.0)),
            float(rng.uniform(0.3, 40.0)),
            float(rng.uniform(0.1, 9.0)),
        )
        for _ in range(40)
    ]
    return [
        ThermalRC2Parameters(
            room_loss_per_hour=loss,
            room_mass_exchange_per_hour=exchange,
            mass_capacity_ratio=ratio,
            electric_gain_kelvin_per_kwh=gain,
        )
        for loss, exchange, ratio, gain in models
    ]


def _reference_matrices() -> dict[str, list[np.ndarray]]:
    """Return the matrices the reference passes to ``expm``, by the function that calls it."""
    rng = _rng(2)
    with _captured_expm() as transitions:
        for model in _room_models(rng):
            # 0 s gives a zero matrix, 300 s is the step of fit_room_model, at most 60 s
            # those of estimate_thermal_state.
            for seconds in (0.0, 0.25, 1.0, 17.5, 60.0, 300.0, 900.0, 3600.0, 86400.0):
                thermallearning.rc2_transition(model, seconds)
            thermallearning.rc2_transition(model, float(rng.uniform(0.0, 7200.0)))
    durations = [0.0, 1.0, 60.0, 123.45, 300.0, 900.0, 900.125, 3600.0, 86400.0]
    random_durations = [float(value) for value in rng.uniform(0.5, 7200.0, 4)]

    with _captured_expm() as dynamics:
        for building, distribution, flow_or_fan in _distributions(rng):
            for seconds in (*durations, *random_durations):
                thermaldistribution.build_distribution_dynamics(
                    building, distribution, seconds=seconds, flow_or_fan=flow_or_fan
                )
    with _captured_expm() as steps:
        for building, distribution, flow_or_fan in _distributions(rng):
            nodes = len(thermaldistribution.distribution_state_names(distribution))
            for seconds in (*durations, *random_durations):
                thermaldistribution.step_distribution(
                    building,
                    distribution,
                    [float(value) for value in rng.uniform(15.0, 45.0, nodes)],
                    thermal_power_w=float(rng.uniform(0.0, 9000.0)),
                    outdoor_temperature_c=float(rng.uniform(-15.0, 30.0)),
                    seconds=seconds,
                    flow_or_fan=flow_or_fan,
                )
    return {
        "thermallearning.rc2_transition": transitions,
        "thermaldistribution.build_distribution_dynamics": dynamics,
        "thermaldistribution.step_distribution": steps,
    }


_REFERENCE_INPUTS = {
    "rc2_transition": "the room model of tests/conftest.py and 40 random room models",
    "build_distribution_dynamics": (
        "direct, air, water and buffered water distributions with the settings of "
        "tests/test_thermaldistribution.py and with random settings"
    ),
    "step_distribution": (
        "direct, air, water and buffered water distributions with the settings of "
        "tests/test_thermaldistribution.py and with random settings, from random states"
    ),
}


def _reference_cases() -> list[Case]:
    """Return the cases of ``expm`` on the matrices of the reference."""
    cases = []
    for function, matrices in _reference_matrices().items():
        caller = function.rpartition(".")[2]
        sizes = sorted({matrix.shape[0] for matrix in matrices})
        case = Case(
            f"scipy/linalg/expm_each_{caller}",
            expm_each,
            f"scipy.linalg.expm on the {len(matrices)} matrices {function} passed to it "
            f"({', '.join(f'{n} x {n}' for n in sizes)}), captured while it ran: "
            f"{_REFERENCE_INPUTS[caller]}, over durations of 0 s (a zero matrix, which gives "
            f"the identity) to a day. Uniform random numbers of default_rng([{SEED}, 2]).",
        )
        case.sweep("captured", ("matrices",), matrices)
        structure = Case(
            f"scipy/linalg/pick_pade_structure_{caller}",
            pick_pade_structure,
            f"The Padé order and squarings of the matrices of scipy/linalg/expm_each_{caller} "
            "that are not diagonal.",
        )
        structure.sweep("captured", ("matrices",), [m for m in matrices if not _is_diagonal(m)])
        cases += [case, structure]
    return cases


def _is_diagonal(matrix: np.ndarray) -> bool:
    """Return whether a matrix has only zeros off the diagonal."""
    return not np.any(matrix - np.diag(np.diag(matrix)) != 0)


# --------------------------------------------------------------------------------------
# expm: branches and sweeps
# --------------------------------------------------------------------------------------
SCALES = (1e-9, 1e-4, 3e-3, 0.02, 0.07, 0.2, 0.5, 1.0, 2.0, 3.5, 6.0, 12.0, 40.0, 300.0, 1e5)


def _require_orders(structure: dict[str, list[int]], what: str) -> None:
    """Raise if the matrices of a case do not reach every Padé order and a squaring.

    Raises:
        ValueError: If an order or the scaling is not covered.
    """
    orders = set(structure["order"])
    if orders != {3, 5, 7, 9, 13} or max(structure["squarings"]) < 3:
        raise ValueError(
            f"{what}: orders {sorted(orders)}, at most {max(structure['squarings'])} squarings"
        )
    unscaled = {
        s for m, s in zip(structure["order"], structure["squarings"], strict=True) if m == 13
    }
    if 0 not in unscaled:
        raise ValueError(f"{what}: no matrix of order 13 without scaling")


def _dense_cases() -> list[Case]:
    """Return the cases of dense random matrices of every order and size."""
    rng = _rng(4)
    matrices = []
    for n in (2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 23, 24, 31, 32):
        # From 15 rows on a third of the scales, which still gives every order.
        for scale in SCALES if n < 15 else SCALES[1::3]:
            matrices.append(_matrix(rng, n, n) * scale / np.sqrt(n))
    structure = Case(
        "scipy/linalg/pick_pade_structure_dense",
        pick_pade_structure,
        "The Padé order (3, 5, 7, 9, 13) and the squarings expm chooses for the matrices of "
        "scipy/linalg/expm_each_dense.",
    )
    _require_orders(structure.sweep("all", ("matrices",), matrices), "dense matrices")
    dense = Case(
        "scipy/linalg/expm_each_dense",
        expm_each,
        f"scipy.linalg.expm of dense matrices of 2 to {MAX_ORDER} rows: standard normal "
        f"numbers of default_rng([{SEED}, 4]) times {len(SCALES)} scales from 1e-9 to 1e5 "
        "(5 of them from 15 rows on) "
        "over the square root of the size, which gives every Padé order and up to "
        f"{max(_squarings(matrices))} squarings.",
    )
    dense.sweep("all", ("matrices",), matrices)
    return [structure, dense]


PADE_COEFFICIENTS = (
    1.1191048088221578e-11,
    1.1167770708198077e-6,
    4.982612431049347e-1,
    6.56628625e5,
)


def _plain_product(a: np.ndarray, b: np.ndarray) -> np.ndarray:
    """Return the product of two small matrices without BLAS, the same on every machine."""
    return np.array([[sum(a[i, :] * b[:, j]) for j in range(a.shape[1])] for i in range(len(a))])


def _power_estimates(a: np.ndarray) -> tuple[float, float, float, float]:
    """Return ``d6``, ``d8``, ``d10`` of ``pick_pade_structure`` and ``d10`` of ``A^10 + A^8``."""
    a2 = _plain_product(a, a)
    a4 = _plain_product(a2, a2)
    a6 = _plain_product(a4, a2)
    a8 = _plain_product(a4, a4)
    a10 = _plain_product(a6, a4)

    def norm1(matrix: np.ndarray) -> float:
        return float(np.abs(matrix).sum(axis=0).max())

    return (
        norm1(a6) ** (1.0 / 6.0),
        norm1(a8) ** 0.125,
        norm1(a10) ** 0.1,
        norm1(a10 + a8) ** 0.1,
    )


def _backward_error_matrices(rng: np.random.Generator) -> list[np.ndarray]:
    """Return matrices whose Padé order the backward error decides, not the norm.

    ``c * [[1, 1], [-1, -1]]`` has a square of zero, so the estimates ``d4`` to ``d10``
    are zero and every order passes the test of the norm; the powers of ``|A|`` then
    reject an order from ``(2 c)**(2 m) > coeff[m]`` on. ``c`` goes over the range and
    steps float by float over each limit, and over ``coeff + 0.5``.

    The last matrices are scaled so that ``d10`` lies just below ``4.25 * 2``: one
    squaring. They are the first of the stream with ``d6 > d10 > d8``, so ``d10`` decides,
    and it must be the norm of ``A^10`` alone: ``pick_pade_structure`` computes ``A^10``
    into the memory that held ``A^8``, and adding the two gives two squarings.
    """
    nilpotent = np.array([[1.0, 1.0], [-1.0, -1.0]])
    factors = [float(c) for c in np.exp(np.linspace(np.log(1e-3), np.log(1e6), 40))]
    for power, coefficient in zip((6, 10, 14, 18), PADE_COEFFICIENTS, strict=True):
        for extra in (0.0, 0.5):
            limit = float((coefficient + extra) ** (1.0 / power) / 2.0)
            below = above = limit
            factors.append(limit)
            for _ in range(3):
                below = float(np.nextafter(below, -np.inf))
                above = float(np.nextafter(above, np.inf))
                factors += [below, above]
    matrices = [nilpotent * factor for factor in factors]
    embedded = np.zeros((4, 4))
    embedded[1:3, 1:3] = nilpotent
    matrices += [embedded * factor for factor in factors[::5]]

    found = 0
    while found < 4:
        n = int(rng.integers(2, 5))
        a = _matrix(rng, n, n) * np.exp(rng.uniform(-3.0, 3.0, (n, n)))
        d6, d8, d10, d10_added = _power_estimates(a)
        if not d6 > d10 > d8:
            continue
        scaled = a * (8.5 / d10 * (1.0 - 0.2 * (d10_added / d10 - 1.0)))
        d6, d8, d10, d10_added = _power_estimates(scaled)
        # The correction by the powers of |A| must not add a squaring of its own.
        if d6 > d10 > d8 and d10 < 8.5 < d10_added and _squarings([scaled]) == [1]:
            matrices.append(scaled)
            found += 1
    return matrices


def _backward_error_cases() -> list[Case]:
    """Return the cases of the Padé order of matrices far from normal."""
    matrices = _backward_error_matrices(_rng(22))
    structure = Case(
        "scipy/linalg/pick_pade_structure_backward_error",
        pick_pade_structure,
        "The Padé order and the squarings of the matrices of "
        "scipy/linalg/expm_each_backward_error.",
    )
    chosen = structure.sweep("all", ("matrices",), matrices)
    _require_orders(chosen, "matrices far from normal")
    if chosen["squarings"][-4:] != [1, 1, 1, 1]:
        raise ValueError(f"the matrices scaled by d10: {chosen['squarings'][-4:]} squarings")
    case = Case(
        "scipy/linalg/expm_each_backward_error",
        expm_each,
        "scipy.linalg.expm of matrices far from normal, whose Padé order the backward error "
        "decides: c * [[1, 1], [-1, -1]] (its square is zero) for 40 factors from 1e-3 to "
        "1e6 and float by float over the limit of each order, the same inside a 4 x 4 "
        "matrix, and four matrices whose squarings the norm of A^10 alone decides. "
        f"default_rng([{SEED}, 22]).",
    )
    case.sweep("all", ("matrices",), matrices)
    return [structure, case]


def _squarings(matrices: list[np.ndarray]) -> list[int]:
    """Return the number of squarings of each matrix."""
    return pick_pade_structure(matrices)["squarings"]


def _triangular_matrices(rng: np.random.Generator) -> list[np.ndarray]:
    """Return triangular matrices of every order, with and without equal diagonal elements."""
    matrices = []
    for n in (2, 3, 4, 5, 8, 12, 17, 32):
        for scale in SCALES if n < 17 else SCALES[1::3]:
            full = _matrix(rng, n, n) * scale / np.sqrt(n)
            upper = np.triu(full)
            lower = np.tril(full)
            # Equal neighbours on the diagonal: the limit of the divided difference.
            equal = np.triu(full)
            equal[np.arange(n), np.arange(n)] = equal[0, 0]
            # Only the first off-diagonal, and a strictly triangular (nilpotent) matrix.
            band = np.diag(np.diag(full)) + np.diag(np.diag(full, -1), -1)
            nilpotent = np.triu(full, 1)
            matrices += [upper, lower, equal, band, nilpotent]
    return matrices


# The first superdiagonals of matrices that are zero elsewhere and whose ratio of norms
# equals the largest one of the orders 3, 5, 7 and 9 in every bit, with the order scipy
# then takes: the next one.
_THRESHOLD_SUPERDIAGONALS: tuple[tuple[int, tuple[float, ...]], ...] = (
    (5, (0.014955852179582917, 0.01495585217958292, 0.01495585217958292, 0.01495585217958292)),
    (7, (0.253939833006323, 0.253939833006323, 0.253939833006323, 0.253939833006323)),
    (
        9,
        (
            2.607456514722339,
            0.42768805482733196,
            0.8553761096546639,
            0.8553761096546639,
            0.8553761096546639,
            0.8553761096546639,
            0.42768805482733196,
            2.6074565147223403,
        ),
    ),
    (
        13,
        (
            5.755412788085229,
            0.9440315825656806,
            1.8880631651313613,
            1.8880631651313613,
            1.8880631651313613,
            1.8880631651313613,
            0.9440315825656806,
            5.755412788085234,
        ),
    ),
)


def _pivot_threshold_and_thread_cases() -> list[Case]:
    """Return the cases of a zero pivot, of the exact thresholds and of the thread count.

    Raises:
        RuntimeError: If scipy does not do what the cases are there for.
    """
    square_zero = np.array([[1.0, 1.0], [-1.0, -1.0]])
    singular_matrices = [2.0**54 * square_zero, 2.0**55 * square_zero]
    for matrix in singular_matrices:
        am = np.zeros((5, 2, 2))
        am[0] = matrix
        order, squarings = _pick_pade_structure(am)
        info = _pade_uv_calc(am, order)
        if (order, squarings, info) != (9, 0, 0) or am[1][1, 1] != 0.0:
            raise RuntimeError(
                f"no zero pivot: order {order}, {squarings} squarings, info {info}, "
                f"pivots {am[1].diagonal()}"
            )
    singular = Case(
        "scipy/linalg/expm_each_singular",
        expm_each,
        "scipy.linalg.expm of 2**54 and 2**55 times [[1, 1], [-1, -1]]: order 9 without "
        "scaling, and the second pivot of the Padé denominator is exactly zero. dgetrf "
        "reports it, scipy overwrites that with the 0 of dgetrs and returns "
        "[[inf, inf], [-inf, -inf]] for the first and NaN in every element for the second.",
    )
    singular.sweep("all", ("matrices",), singular_matrices)
    singular_structure = Case(
        "scipy/linalg/pick_pade_structure_singular",
        pick_pade_structure,
        "The Padé order and the squarings of the matrices of scipy/linalg/expm_each_singular.",
    )
    singular_structure.sweep("all", ("matrices",), singular_matrices)

    threshold_matrices = [np.diag(values, 1) for _, values in _THRESHOLD_SUPERDIAGONALS]
    thresholds = Case(
        "scipy/linalg/expm_each_thresholds",
        expm_each,
        "scipy.linalg.expm of four matrices that are zero apart from their first "
        "superdiagonal (5 and 9 rows) and whose ratio of norms equals the largest one of the "
        "orders 3, 5, 7 and 9 in every bit: scipy compares with <, so each takes the next "
        "order, 5, 7, 9 and 13, without scaling.",
    )
    thresholds.sweep("all", ("matrices",), threshold_matrices)
    thresholds_structure = Case(
        "scipy/linalg/pick_pade_structure_thresholds",
        pick_pade_structure,
        "The Padé order and the squarings of the matrices of scipy/linalg/expm_each_thresholds.",
    )
    structure = thresholds_structure.sweep("all", ("matrices",), threshold_matrices)
    expected = [order for order, _ in _THRESHOLD_SUPERDIAGONALS]
    if structure["order"] != expected or any(structure["squarings"]):
        raise RuntimeError(f"the matrices on the thresholds have the structure {structure}")

    with _captured_expm() as captured:
        step = thermaldistribution.step_distribution(
            _building(),
            _water(buffer=_buffer()),
            [20.0] * 5,
            thermal_power_w=1723.4,
            outdoor_temperature_c=6.0,
            seconds=900.0,
        )
    (matrix,) = captured
    element = float(scipy.linalg.expm(matrix)[9, 0]).hex()
    energy = step.buffer_to_water_energy_j
    if element != "0x1.d2bb6487099afp+1" or energy != 183561.1075118184:
        raise RuntimeError(
            f"expm[9, 0] is {element} and the energy {energy!r}: not the values of one "
            "OpenBLAS thread"
        )
    one_thread = Case(
        "scipy/linalg/expm_each_one_thread",
        expm_each,
        "scipy.linalg.expm of the 12 x 12 matrix of thermaldistribution.step_distribution "
        "for the building and the buffered water distribution of "
        "tests/test_thermaldistribution.py, all five nodes at 20 °C, 1723.4 W, 6 °C outside, "
        "900 s. In one OpenBLAS thread, as recorded, the element [9, 0] is "
        "0x1.d2bb6487099afp+1 and step_distribution returns a buffer_to_water_energy_j of "
        "183561.1075118184. With the 22 threads OpenBLAS takes by default on the machine of "
        "the review, scipy itself returns 0x1.d2bb6487099aep+1 and the energy "
        "183561.10751181695 (dgetrs gives each thread some of the right hand sides).",
    )
    one_thread.sweep("the step of 900 s", ("matrices",), [matrix])
    return [singular, singular_structure, thresholds, thresholds_structure, one_thread]


def _branch_cases() -> list[Case]:
    """Return the cases of the branches of ``expm`` outside of the dense path."""
    rng = _rng(5)
    triangular_matrices = _triangular_matrices(rng)
    triangular_structure = Case(
        "scipy/linalg/pick_pade_structure_triangular",
        pick_pade_structure,
        "The Padé order and the squarings of the matrices of scipy/linalg/expm_each_triangular.",
    )
    _require_orders(
        triangular_structure.sweep("all", ("matrices",), triangular_matrices),
        "triangular matrices",
    )
    triangular = Case(
        "scipy/linalg/expm_each_triangular",
        expm_each,
        "scipy.linalg.expm of triangular matrices of 2 to 32 rows over the scales of the "
        "dense case (5 of them from 17 rows on): upper, lower, with one value on the whole "
        "diagonal (equal neighbours), "
        "with the diagonal and the first lower off-diagonal only, and strictly upper "
        "(nilpotent). Scaled ones take the branch that recomputes the diagonal and the first "
        f"off-diagonal after each squaring. Standard normal numbers of default_rng([{SEED}, 5]).",
    )
    triangular.sweep("all", ("matrices",), triangular_matrices)

    diagonal = Case(
        "scipy/linalg/expm_each_diagonal",
        expm_each,
        "scipy.linalg.expm of diagonal matrices (exp of the diagonal): random ones of 2 to 40 "
        "rows, zero matrices (the identity, as for a duration of 0 s), with -0.0 off the "
        "diagonal (still diagonal), and with large, infinite and NaN diagonal elements. "
        f"Standard normal numbers of default_rng([{SEED}, 5]).",
    )
    diagonals = [np.diag(rng.standard_normal(n) * 10.0) for n in (2, 3, 4, 7, 12, 33, 40)]
    diagonals += [np.zeros((n, n)) for n in (2, 4, 12)]
    negative_zero = np.diag(rng.standard_normal(4))
    negative_zero[0, 3] = -0.0
    negative_zero[2, 1] = -0.0
    diagonals += [
        negative_zero,
        np.diag([800.0, -800.0, 709.78, -745.2]),
        np.diag([np.inf, -np.inf, np.nan, 1.0]),
        np.diag([np.nan, 0.5]),
    ]
    diagonal.sweep("all", ("matrices",), diagonals)

    shapes = Case(
        "scipy/linalg/expm_shapes",
        scipy.linalg.expm,
        "scipy.linalg.expm of arrays that are not one matrix of two rows or more: one "
        "element without or with one dimension, 1 x 1, stacks of matrices (dense, "
        "triangular and diagonal slices), stacks of 1 x 1 matrices, and arrays without "
        f"elements. Standard normal numbers of default_rng([{SEED}, 5]).",
    )
    stack = rng.standard_normal((2, 3, 4, 4))
    stack[0, 1] = np.triu(stack[0, 1]) * 9.0
    stack[1, 0] = np.diag(np.diag(stack[1, 0]))
    stack[1, 2] = 0.0
    shapes.call("no dimension", np.array(0.7310585786300049))
    shapes.call("one element", np.array([-1.3862943611198906]))
    shapes.call("1 x 1", np.array([[2.302585092994046]]))
    shapes.call("stack of 1 x 1", rng.standard_normal((3, 2, 1, 1)))
    shapes.call("stack of 4 x 4", stack)
    shapes.call("stack of one", rng.standard_normal((1, 5, 5)) * 4.0)
    shapes.call("0 x 0", np.zeros((0, 0)))
    shapes.call("stack of 0 x 0", np.zeros((3, 0, 0)))
    shapes.call("empty stack of 2 x 2", np.zeros((0, 2, 2)))

    errors = Case(
        "scipy/linalg/expm_errors",
        scipy.linalg.expm,
        "The exceptions of scipy.linalg.expm: an array of one dimension with several "
        "elements or with none, and matrices that are not square.",
    )
    errors.call("vector", np.array([1.0, 2.0, 3.0]))
    errors.call("empty vector", np.zeros(0))
    errors.call("2 x 3", np.ones((2, 3)))
    errors.call("stack of 3 x 2", np.ones((4, 3, 2)))
    errors.call("0 x 2", np.zeros((0, 2)))

    extreme = Case(
        "scipy/linalg/expm_each_extreme",
        expm_each,
        "scipy.linalg.expm at the ends of the range of a double: tiny and huge elements "
        "(many squarings, overflow of the powers to infinity, factors of the Padé "
        "denominator with NaN; none of them has a pivot of exactly zero, see "
        "scipy/linalg/expm_each_singular), defective and rotation matrices. Standard normal "
        f"numbers of default_rng([{SEED}, 5]).",
    )
    base = _matrix(rng, 4, 4)
    extremes = [
        base * 1e-300,
        base * 1e-160,
        base * 1e-20,
        base * 1e8,
        base * 1e30,
        base * 1e100,
        base * 1e200,
        base * 1e300,
        np.array([[0.0, 1e-320], [1e-320, 0.0]]),
        np.array([[0.0, np.pi], [-np.pi, 0.0]]),
        np.array([[0.0, 1000.0], [-1000.0, 0.0]]),
        np.array([[1.0, 1.0], [0.0, 1.0]]) * 50.0,
        np.array([[-700.0, 1.0], [1.0, -700.0]]),
        np.array([[710.0, 1.0], [1.0, 710.0]]),
        np.full((3, 3), 1.7976931348623157e308),
        np.full((5, 5), 1e150),
    ]
    extreme.sweep("all", ("matrices",), extremes)

    nonfinite = Case(
        "scipy/linalg/expm_each_nonfinite",
        expm_each,
        "scipy.linalg.expm of matrices with NaN and infinite elements, for which scipy "
        "raises nothing: one such element at each place of a dense 3 x 3 matrix, in dense "
        "matrices of 2 to 12 rows at several scales, and in triangular matrices. Standard "
        f"normal numbers of default_rng([{SEED}, 5]).",
    )
    broken = []
    for value in (np.nan, np.inf, -np.inf):
        for row in range(3):
            for column in range(3):
                matrix = _matrix(rng, 3, 3)
                matrix[row, column] = value
                broken.append(matrix)
        for n in (2, 4, 5, 8, 12):
            for scale in (1e-3, 0.3, 4.0, 50.0):
                matrix = _matrix(rng, n, n) * scale
                matrix[int(rng.integers(n)), int(rng.integers(n))] = value
                broken.append(matrix)
                upper = np.triu(_matrix(rng, n, n)) * scale
                upper[0, n - 1] = value
                broken.append(upper)
                lower = np.tril(_matrix(rng, n, n)) * scale
                lower[n - 1, n - 1] = value
                broken.append(lower)
    broken += [np.full((4, 4), np.nan), np.full((3, 3), np.inf), np.full((2, 2), -np.inf)]
    nonfinite.sweep("all", ("matrices",), broken)
    return [
        triangular_structure,
        triangular,
        diagonal,
        shapes,
        errors,
        extreme,
        nonfinite,
    ]


# --------------------------------------------------------------------------------------
# Grid interpolation: the recorded functions
# --------------------------------------------------------------------------------------
TABLE = Path(gridinterpolator.__file__).parent.parent / "data" / "regular_grid_interpolator.pkl"


def regular_grid_interpolator(
    points: list[np.ndarray], values: np.ndarray, fill_value: Optional[float], xi: np.ndarray
) -> np.ndarray:
    """Return scipy's linear interpolation of ``values`` on the grid ``points`` at ``xi``.

    Builds ``RegularGridInterpolator(points, values, method="linear", bounds_error=False,
    fill_value=fill_value)`` and calls it, as ``SwitchableGridInterpolator`` does.
    """
    interpolator = RegularGridInterpolator(
        tuple(points), values, method="linear", bounds_error=False, fill_value=fill_value
    )
    return np.asarray(interpolator(xi))


def linear_grid_interpolator(
    grid: list[np.ndarray], values: np.ndarray, fill_value: Optional[float], xi: np.ndarray
) -> np.ndarray:
    """Return ``LinearGridInterpolator(grid, values, fill_value)(xi)`` of the reference."""
    # Also grids the reference rejects: not always two axes.
    axes = cast(tuple[Any, Any], tuple(grid))
    return gridinterpolator.LinearGridInterpolator(axes, values, fill_value)(xi)


def switchable_grid_interpolator(
    grid: list[np.ndarray],
    values: np.ndarray,
    fill_value: Optional[float],
    backend: str,
    xi: np.ndarray,
) -> np.ndarray:
    """Return ``SwitchableGridInterpolator(...)(xi)`` of the reference with a backend."""
    axes = cast(tuple[Any, Any], tuple(grid))
    linear = gridinterpolator.LinearGridInterpolator(axes, values, fill_value)
    return gridinterpolator.SwitchableGridInterpolator(linear, lambda: backend)(xi)


def switchable_grid_interpolator_table(pickled: bytes, backend: str, xi: np.ndarray) -> np.ndarray:
    """Return the values of a pickled table at ``xi`` with a backend.

    The table is loaded with ``load_grid_interpolator`` and evaluated with
    ``SwitchableGridInterpolator``, as ``prediction/interpolator.py`` does.
    """
    linear = gridinterpolator.load_grid_interpolator(io.BytesIO(pickled))
    return gridinterpolator.SwitchableGridInterpolator(linear, lambda: backend)(xi)


def load_grid_interpolator(pickled: bytes) -> dict[str, Any]:
    """Return what ``load_grid_interpolator`` of the reference reads from a pickle.

    Returns:
        ``grid``: the two axes; ``values``: the table; ``fill_value``: None or the fill
        value as a float (the reference keeps an int, a bool or an array of one number and
        stores it into a float array on every call).
    """
    loaded = gridinterpolator.load_grid_interpolator(io.BytesIO(pickled))
    fill_value = None
    if loaded.fill_value is not None:
        # Also an array of one number, with or without a dimension.
        fill_value = float(np.asarray(loaded.fill_value, dtype=float).reshape(()))
    return {"grid": list(loaded.grid), "values": loaded.values, "fill_value": fill_value}


def grid_interpolator_backend(name: str) -> str:
    """Return ``str(GridInterpolatorBackend(name))`` of the reference."""
    return str(gridinterpolator.GridInterpolatorBackend(name))


# --------------------------------------------------------------------------------------
# Grid interpolation: the inputs of the reference
# --------------------------------------------------------------------------------------
class _RecordingInterpolator:
    """Stands in for the interpolator of the reference and keeps the points it is asked for."""

    def __init__(self, inner: Any, seen: list[np.ndarray]) -> None:
        """Wrap an interpolator.

        Args:
            inner: The interpolator that answers.
            seen: The list the points of every call are appended to.
        """
        self._inner = inner
        self._seen = seen

    def __call__(self, xi: Any) -> np.ndarray:
        """Keep the points and return the values of the wrapped interpolator."""
        self._seen.append(np.array(xi, dtype=np.float64))
        return np.asarray(self._inner(xi))


def _table_points_of_the_reference(rng: np.random.Generator) -> np.ndarray:
    """Return the points ``prediction/interpolator.py`` asks the table for.

    ``SelfConsumptionProbabilityInterpolator`` asks in two places: ``_load_distribution``
    (one mean load with every minute-load level) and ``calculate_self_consumption`` (the
    points of ``_generate_points``: one mean load with PV steps of 50 W).
    """
    seen: list[np.ndarray] = []
    loads = [0.0, 50.0, 137.5, 1725.0, 3449.999, 3450.0, 4000.0, -20.0]
    loads += [float(value) for value in rng.uniform(0.0, 3600.0, 14)]
    powers = [0.0, 1.0, 49.9, 50.0, 2500.5, 4950.0, 9000.0]
    with patch.object(
        selfconsumption,
        "configured_grid_interpolator_backend",
        lambda: gridinterpolator.GridInterpolatorBackend.SCIPY,
    ):
        consumer: Any = selfconsumption.SelfConsumptionProbabilityInterpolator(TABLE)
        consumer.interpolator = _RecordingInterpolator(consumer.interpolator, seen)
        for load in loads:
            for power in (*powers, float(rng.uniform(0.0, 6000.0))):
                consumer._expected_direct_consumption(load, power)
                points, _ = consumer._generate_points(load, power)
                consumer.interpolator(points)
    return np.vstack(seen)


def _table_points(rng: np.random.Generator, grid: tuple[np.ndarray, ...]) -> np.ndarray:
    """Return points on and around a table, like ``tests/test_gridinterpolator.py`` makes them."""
    g0, g1 = grid
    random = np.column_stack(
        [
            rng.uniform(g0[0] - 100.0, g0[-1] + 100.0, 3000),
            rng.uniform(g1[0] - 100.0, g1[-1] + 100.0, 3000),
        ]
    )
    nodes = np.array(np.meshgrid(g0[::3], g1[::3], indexing="ij")).reshape(2, -1).T
    edges = np.array(
        [[g0[0], g1[0]], [g0[-1], g1[-1]], [g0[-1], g1[0]], [np.nan, g1[0]], [g0[0], np.nan]]
    )
    return np.vstack([random, nodes, edges])


def _table_cases() -> list[Case]:
    """Return the cases of the table of the reference."""
    rng = _rng(6)
    pickled = TABLE.read_bytes()
    table = Case(
        "scipy/gridinterpolator/load_grid_interpolator_table",
        load_grid_interpolator,
        "load_grid_interpolator on the self-consumption table of the reference "
        "(akkudoktoreos/data/regular_grid_interpolator.pkl, a pickle of protocol 4): the two "
        "axes, the 70 x 100 values and the fill value.",
    )
    loaded = table.call("the table of the reference", pickled)

    asked = _table_points_of_the_reference(rng)
    around = _table_points(rng, tuple(loaded["grid"]))
    evaluated = Case(
        "scipy/gridinterpolator/switchable_grid_interpolator_table",
        switchable_grid_interpolator_table,
        "The self-consumption table of the reference evaluated with both backends of "
        f"SwitchableGridInterpolator: at the {len(asked)} points "
        "prediction/interpolator.py asked for while _expected_direct_consumption and the "
        "points of calculate_self_consumption ran for 22 mean loads and 8 PV powers "
        f"(captured), and at {len(around)} points on and around the table as "
        "tests/test_gridinterpolator.py makes them (uniform random numbers of "
        f"default_rng([{SEED}, 6]), every third node, corners, NaN).",
    )
    for backend in ("scipy", "numpy"):
        evaluated.sweep(f"{backend}: points of the reference", ("xi",), pickled, backend, asked)
        evaluated.sweep(f"{backend}: points on and around", ("xi",), pickled, backend, around)
    return [table, evaluated]


# --------------------------------------------------------------------------------------
# Grid interpolation: branches and sweeps
# --------------------------------------------------------------------------------------
def _axis(rng: np.random.Generator, points: int) -> np.ndarray:
    """Return a strictly ascending axis of irregular steps around zero."""
    return np.cumsum(rng.uniform(0.05, 3.0, points)) - rng.uniform(0.0, 4.0)


def _points_around(rng: np.random.Generator, grid: list[np.ndarray]) -> np.ndarray:
    """Return points for every branch of the interpolation on a grid.

    Random points inside and outside, the nodes, points on grid lines, the corners, the
    neighbours of the edges (one step of a double outside and inside), far points, and
    NaN and infinite coordinates.
    """
    g0, g1 = (np.sort(axis) for axis in grid)
    # The random coordinates lie around the finite points of an axis.
    low0, high0 = g0[np.isfinite(g0)][[0, -1]]
    low1, high1 = g1[np.isfinite(g1)][[0, -1]]
    span0 = max(high0 - low0, 1.0)
    span1 = max(high1 - low1, 1.0)
    random = np.column_stack(
        [
            rng.uniform(low0 - 0.3 * span0, high0 + 0.3 * span0, 160),
            rng.uniform(low1 - 0.3 * span1, high1 + 0.3 * span1, 160),
        ]
    )
    inside = np.column_stack([rng.uniform(low0, high0, 80), rng.uniform(low1, high1, 80)])
    nodes = np.array(np.meshgrid(g0, g1, indexing="ij")).reshape(2, -1).T
    on_lines = np.vstack(
        [
            np.column_stack([rng.choice(g0, 30), rng.uniform(low1, high1, 30)]),
            np.column_stack([rng.uniform(low0, high0, 30), rng.choice(g1, 30)]),
        ]
    )
    x, y = float(rng.uniform(low0, high0)), float(rng.uniform(low1, high1))
    special = np.array(
        [
            [np.nextafter(g0[0], -np.inf), y],
            [np.nextafter(g0[0], np.inf), y],
            [np.nextafter(g0[-1], np.inf), y],
            [np.nextafter(g0[-1], -np.inf), y],
            [x, np.nextafter(g1[0], -np.inf)],
            [x, np.nextafter(g1[0], np.inf)],
            [x, np.nextafter(g1[-1], np.inf)],
            [x, np.nextafter(g1[-1], -np.inf)],
            [g0[0] - 1e6, y],
            [g0[-1] + 1e6, g1[-1] + 1e9],
            [x, -1e300],
            [1e300, y],
            [np.nan, y],
            [x, np.nan],
            [np.nan, np.nan],
            [np.nan, g1[-1] + 5.0],
            [g0[0] - 5.0, np.nan],
            [np.inf, y],
            [-np.inf, y],
            [x, np.inf],
            [x, -np.inf],
            [np.inf, np.nan],
            [0.0, 0.0],
            [-0.0, -0.0],
        ]
    )
    return np.vstack([random, inside, nodes, on_lines, special])


def _grids(rng: np.random.Generator) -> list[tuple[str, list[np.ndarray], np.ndarray]]:
    """Return named grids with values, as both backends take them."""
    grids: list[tuple[str, list[np.ndarray], np.ndarray]] = []
    for rows, columns in ((7, 9), (2, 2), (2, 5), (6, 2), (3, 3)):
        grid = [_axis(rng, rows), _axis(rng, columns)]
        grids.append((f"{rows} x {columns}", grid, rng.standard_normal((rows, columns))))
    # Values below zero and -0.0: the sum of four terms of -0.0.
    grid = [np.array([-2.5, -1.0, 0.0, 0.75, 3.0]), np.array([-4.0, 0.0, 1.5, 2.0])]
    negative = -np.abs(rng.standard_normal((5, 4)))
    negative[1:4, 0:3] = -0.0
    grids.append(("negative values and -0.0", grid, negative))
    signs = rng.standard_normal((5, 4))
    signs[2, 1] = -0.0
    signs[3, 2] = 0.0
    grids.append(("-0.0 and 0.0 between values of both signs", grid, signs))
    # NaN and infinite values.
    broken = rng.standard_normal((5, 4))
    broken[0, 0] = np.nan
    broken[2, 2] = np.inf
    broken[4, 3] = -np.inf
    grids.append(("NaN and infinite values", grid, broken))
    # Axes that end in infinity are strictly ascending for both backends.
    infinite = [np.array([-np.inf, -1.0, 0.5, np.inf]), np.array([0.0, 1.0, np.inf])]
    grids.append(("axes that end in infinity", infinite, rng.standard_normal((4, 3))))
    # Huge and tiny steps.
    wide = [np.array([-1e300, -1e-300, 0.0, 5e-324, 1e300]), np.array([0.0, 1e-310, 1.0])]
    grids.append(("huge and tiny steps", wide, rng.standard_normal((5, 3))))
    return grids


FILL_VALUES: tuple[Optional[float], ...] = (0.0, float("nan"), 7.25, -0.0, None)


def _fill_label(fill_value: Optional[float]) -> str:
    """Return the label of a fill value."""
    return "extrapolated" if fill_value is None else f"fill value {fill_value!r}"


def _point_shapes(rng: np.random.Generator) -> list[tuple[str, np.ndarray]]:
    """Return points of every shape, also those a backend raises for."""
    pair = rng.uniform(0.0, 3.0, 2)
    return [
        ("no dimension", np.array(1.0)),
        ("(2,)", pair),
        ("(3,)", rng.uniform(0.0, 3.0, 3)),
        ("(4,)", rng.uniform(0.0, 3.0, 4)),
        ("(0,)", np.zeros(0)),
        ("(1,)", np.zeros(1)),
        ("(1, 2)", pair.reshape(1, 2)),
        ("(0, 2)", np.zeros((0, 2))),
        ("(0, 3)", np.zeros((0, 3))),
        ("(2, 0)", np.zeros((2, 0))),
        ("(2, 3)", rng.uniform(0.0, 3.0, (2, 3))),
        ("(5, 1)", rng.uniform(0.0, 3.0, (5, 1))),
        ("(2, 3, 2)", rng.uniform(-1.0, 4.0, (2, 3, 2))),
        ("(3, 0, 2)", np.zeros((3, 0, 2))),
        ("(2, 1, 2, 2)", rng.uniform(-1.0, 4.0, (2, 1, 2, 2))),
        ("(2, 2, 3)", rng.uniform(0.0, 3.0, (2, 2, 3))),
    ]


def _scipy_interpolator_cases() -> list[Case]:
    """Return the cases of scipy's ``RegularGridInterpolator``."""
    rng = _rng(7)
    points = Case(
        "scipy/interpolate/regular_grid_interpolator_points",
        regular_grid_interpolator,
        "scipy's RegularGridInterpolator (linear, bounds_error=False) on grids of irregular "
        "steps: random points inside and outside, nodes, points on grid lines, corners, the "
        "doubles next to the edges, far points, NaN and infinite coordinates; with fill "
        "values (also NaN and -0.0) and extrapolated; on values with -0.0, NaN and infinity, "
        "axes that end in infinity, axes with one point and descending axes. Random numbers "
        f"of default_rng([{SEED}, 7]).",
    )
    grids = _grids(rng)
    single = [np.array([1.5]), _axis(rng, 5)]
    grids.append(("1 x 5", single, rng.standard_normal((1, 5))))
    grids.append(("5 x 1", single[::-1], rng.standard_normal((5, 1))))
    grids.append(("1 x 1", [np.array([1.5]), np.array([-2.0])], rng.standard_normal((1, 1))))
    ascending = [_axis(rng, 6), _axis(rng, 4)]
    values = rng.standard_normal((6, 4))
    grids.append(("first axis descending", [ascending[0][::-1].copy(), ascending[1]], values))
    grids.append(("second axis descending", [ascending[0], ascending[1][::-1].copy()], values))
    grids.append(
        ("both axes descending", [ascending[0][::-1].copy(), ascending[1][::-1].copy()], values)
    )
    for name, grid, values in grids:
        xi = _points_around(rng, grid)
        for fill_value in FILL_VALUES:
            points.sweep(
                f"{name}, {_fill_label(fill_value)}", ("xi",), grid, values, fill_value, xi
            )

    shapes = Case(
        "scipy/interpolate/regular_grid_interpolator_shapes",
        regular_grid_interpolator,
        "scipy's RegularGridInterpolator for points of every shape: without dimension "
        "(IndexError), of one dimension (read as pairs, ValueError for an odd number), "
        "without elements, of several dimensions, and with a last dimension other than 2 "
        f"(ValueError). Uniform random numbers of default_rng([{SEED}, 7]).",
    )
    grid = [np.array([0.0, 1.0, 3.0]), np.array([0.0, 2.0, 5.0, 6.0])]
    values = rng.standard_normal((3, 4))
    for label, xi in _point_shapes(rng):
        shapes.call(label, grid, values, 7.25, xi)

    errors = Case(
        "scipy/interpolate/regular_grid_interpolator_errors",
        regular_grid_interpolator,
        "The exceptions of the constructor of scipy's RegularGridInterpolator for two "
        "axes: an axis that is neither ascending nor descending (equal points, a turn, "
        "NaN), values of one dimension, and axes of another length than the values.",
    )
    xi = np.array([[0.5, 1.0]])
    errors.call("equal points", [np.array([0.0, 1.0, 1.0]), grid[1]], values, 0.0, xi)
    errors.call("a turn", [grid[0], np.array([0.0, 2.0, 1.0, 6.0])], values, 0.0, xi)
    errors.call("NaN in an axis", [np.array([0.0, np.nan, 3.0]), grid[1]], values, 0.0, xi)
    errors.call(
        "both axes wrong",
        [np.array([0.0, 0.0, 3.0]), np.array([1.0, 1.0, 1.0, 1.0])],
        values,
        0.0,
        xi,
    )
    errors.call("values of one dimension", grid, values[0], 0.0, xi)
    errors.call("values without dimension", grid, np.array(1.0), 0.0, xi)
    errors.call("fewer rows", grid, values[:2], 0.0, xi)
    errors.call("fewer columns", grid, values[:, :3].copy(), 0.0, xi)
    errors.call("transposed", grid, values.T.copy(), 0.0, xi)
    errors.call(
        "a wrong axis and wrong values", [np.array([1.0, 1.0]), grid[1]], values[0], 0.0, xi
    )
    return [points, shapes, errors]


def _reference_interpolator_cases() -> list[Case]:
    """Return the cases of ``LinearGridInterpolator`` and ``SwitchableGridInterpolator``."""
    rng = _rng(8)
    grids = _grids(rng)
    points = Case(
        "scipy/gridinterpolator/linear_grid_interpolator_points",
        linear_grid_interpolator,
        "LinearGridInterpolator of the reference (the numpy backend) on grids of irregular "
        "steps: random points inside and outside, nodes, points on grid lines, corners, the "
        "doubles next to the edges, far points, NaN and infinite coordinates; with fill "
        "values (also NaN and -0.0) and extrapolated; on values with -0.0, NaN and infinity "
        f"and on axes that end in infinity. Random numbers of default_rng([{SEED}, 8]).",
    )
    switchable = Case(
        "scipy/gridinterpolator/switchable_grid_interpolator_points",
        switchable_grid_interpolator,
        "SwitchableGridInterpolator of the reference with the backends scipy and numpy on "
        "the grids and points of scipy/gridinterpolator/linear_grid_interpolator_points. "
        "The backends differ in the sign of zero where all four terms are -0.0: the last two "
        "sweeps have values of -0.0 on the unit square with the fill value -1 and the points "
        "(0.25, 0.25), (1, 1), (2, 2) and (NaN, 2), which give -0, -0, -1, NaN with numpy "
        "and +0, +0, -1, NaN with scipy.",
    )
    for name, grid, values in grids:
        xi = _points_around(rng, grid)
        for fill_value in FILL_VALUES:
            label = f"{name}, {_fill_label(fill_value)}"
            points.sweep(label, ("xi",), grid, values, fill_value, xi)
            for backend in ("scipy", "numpy"):
                switchable.sweep(
                    f"{backend}: {label}", ("xi",), grid, values, fill_value, backend, xi
                )
    # The backends side by side: both add the corners in the order 00, 01, 10, 11, but
    # scipy starts its sum at +0.0.
    unit = [np.array([0.0, 1.0]), np.array([0.0, 1.0])]
    negative_zeros = np.full((2, 2), -0.0)
    side_by_side = np.array([[0.25, 0.25], [1.0, 1.0], [2.0, 2.0], [np.nan, 2.0]])
    for backend in ("scipy", "numpy"):
        switchable.sweep(
            f"{backend}: all values -0.0 on the unit square, fill value -1",
            ("xi",),
            unit,
            negative_zeros,
            -1.0,
            backend,
            side_by_side,
        )

    grid = [np.array([0.0, 1.0, 3.0]), np.array([0.0, 2.0, 5.0, 6.0])]
    values = rng.standard_normal((3, 4))
    shapes = Case(
        "scipy/gridinterpolator/linear_grid_interpolator_shapes",
        linear_grid_interpolator,
        "LinearGridInterpolator for points of every shape: without dimension (IndexError), "
        "one point of one dimension (a value without dimension), without elements, of "
        "several dimensions, and with a last dimension other than 2 (ValueError). Uniform "
        f"random numbers of default_rng([{SEED}, 8]).",
    )
    switchable_shapes = Case(
        "scipy/gridinterpolator/switchable_grid_interpolator_shapes",
        switchable_grid_interpolator,
        "SwitchableGridInterpolator with both backends for points of every shape, where "
        "the backends differ: scipy reads points of one dimension as pairs, numpy as one "
        "point; the exceptions have other messages. Also a backend name that is neither "
        "scipy nor numpy, which selects scipy.",
    )
    for label, xi in _point_shapes(rng):
        shapes.call(label, grid, values, 7.25, xi)
        for backend in ("scipy", "numpy"):
            switchable_shapes.call(f"{backend}: {label}", grid, values, 7.25, backend, xi)

    errors = Case(
        "scipy/gridinterpolator/linear_grid_interpolator_errors",
        linear_grid_interpolator,
        "The exceptions of the constructor of LinearGridInterpolator, in the order it "
        "checks: a grid without two axes, an axis that is not one-dimensional or has fewer "
        "than two points, an axis that is not strictly ascending (descending, equal points, "
        "NaN), values of another shape than the grid.",
    )
    xi = np.array([[0.5, 1.0]])
    errors.call("one axis", [grid[0]], values, 0.0, xi)
    errors.call("three axes", [grid[0], grid[1], grid[0].copy()], values, 0.0, xi)
    errors.call("no axis", [], values, 0.0, xi)
    errors.call("an axis of one point", [np.array([0.0]), grid[1]], values[:1], 0.0, xi)
    errors.call("an axis without points", [grid[0], np.zeros(0)], values[:, :0], 0.0, xi)
    errors.call("an axis of two dimensions", [grid[0].reshape(3, 1), grid[1]], values, 0.0, xi)
    errors.call("an axis without dimension", [np.array(1.0), grid[1]], values, 0.0, xi)
    errors.call("descending", [grid[0][::-1].copy(), grid[1]], values, 0.0, xi)
    errors.call("equal points", [grid[0], np.array([0.0, 2.0, 2.0, 6.0])], values, 0.0, xi)
    errors.call("NaN in an axis", [np.array([0.0, np.nan, 3.0]), grid[1]], values, 0.0, xi)
    errors.call("infinite steps", [np.array([-np.inf, 0.0, np.inf]), grid[1]], values, 0.0, xi)
    errors.call("two infinite points", [np.array([0.0, np.inf, np.inf]), grid[1]], values, 0.0, xi)
    errors.call(
        "second axis short, first descending",
        [grid[0][::-1].copy(), np.array([1.0])],
        values,
        0.0,
        xi,
    )
    errors.call("fewer rows", grid, values[:2], 0.0, xi)
    errors.call("transposed", grid, values.T.copy(), 0.0, xi)
    errors.call("values of one dimension", grid, values[0], 0.0, xi)
    errors.call("values without dimension", grid, np.array(1.0), 0.0, xi)
    errors.call("values of three dimensions", grid, np.zeros((3, 4, 2)), 0.0, xi)
    switchable_shapes.call("another backend name", grid, values, 7.25, "NUMPY", xi)

    backend_names = Case(
        "scipy/gridinterpolator/grid_interpolator_backend",
        grid_interpolator_backend,
        "GridInterpolatorBackend of the reference: its two values and names it does not "
        "have. The ValueError shows the name as repr writes it: in double quotes if it "
        "holds a single quote and no double one, with escapes for quotes, backslashes, "
        "control characters and every character str.isprintable() rejects. The last name "
        "holds the first and last character of every range of characters that are not "
        "printable and their neighbours (Unicode 15.1, without surrogates).",
    )
    for name in (
        "scipy",
        "numpy",
        "SCIPY",
        "cubic",
        "",
        "don't",
        'say "hi"',
        "both ' and \"",
        "a\nb",
        "tab\there",
        "\r\\ \x00\x1f\x7f",
        "\x80\xa0\xad é ÿ",
        "\u0378 \u2028 \ufeff € \ue000",
        "\U0001f600 \U000e0001 \U0010ffff",
    ):
        backend_names.call(ascii(name), name)
    backend_names.call(
        "the characters at the ends of the ranges repr escapes",
        "".join(_printable_boundaries()),
    )
    return [points, switchable, shapes, switchable_shapes, errors, backend_names]


def _printable_boundaries() -> list[str]:
    """Return the characters where ``str.isprintable`` changes, and their neighbours."""
    characters = []
    for code in range(1, 0x110000):
        if chr(code).isprintable() != chr(code - 1).isprintable():
            characters += [chr(code - 1), chr(code)]
    characters.append(chr(0x10FFFF))
    return [character for character in characters if not 0xD800 <= ord(character) <= 0xDFFF]


def _settled(value: Any) -> Any:
    """Return a value whose x87 long doubles have zeros in their six unused bytes.

    A long double has 10 bytes in 16. numpy leaves the other six as the memory was, so the
    bytes of such an array, and a pickle of it, would differ from run to run. Tuples are
    settled element by element; everything else is returned as it is.
    """
    if isinstance(value, tuple):
        return tuple(_settled(item) for item in value)
    if not isinstance(value, np.ndarray) or value.dtype.kind not in "fc":
        return value
    if value.dtype.itemsize != 16 * (2 if value.dtype.kind == "c" else 1):
        return value
    column_major = value.flags.f_contiguous and not value.flags.c_contiguous
    raw = np.frombuffer(value.tobytes(order="A"), dtype=np.uint8).copy().reshape(-1, 16)
    if value.dtype.byteorder == ">":
        raw[:, :6] = 0
    else:
        raw[:, 10:] = 0
    settled = np.frombuffer(raw.tobytes(), dtype=value.dtype)
    return settled.reshape(value.shape, order="F" if column_major else "C").copy(order="K")


def _pickled_interpolator(protocol: int = 4, **changes: Any) -> bytes:
    """Return the pickle of a scipy interpolator on a small grid, with changed attributes.

    Args:
        protocol: The pickle protocol.
        **changes: Attributes of the interpolator to set before pickling; ``...`` deletes
            the attribute.
    """
    rng = _rng(9)
    grid = (np.array([0.0, 1.0, 3.0]), np.array([0.0, 2.0, 5.0, 6.0]))
    interpolator = RegularGridInterpolator(
        grid, rng.standard_normal((3, 4)), method="linear", bounds_error=False, fill_value=7.25
    )
    for name, value in changes.items():
        if value is ...:
            delattr(interpolator, name)
        else:
            setattr(interpolator, name, _settled(value))
    return pickle.dumps(interpolator, protocol=protocol)


def _integer_booleans(pickled: bytes) -> bytes:
    """Return a pickle of protocol 3 with its ``False`` and ``True`` as the integers 0 and 1.

    Raises:
        ValueError: If the pickle has frames, whose lengths the change would break.
    """
    if pickled[1] > 3:
        raise ValueError("a pickle of protocol 4 or 5 has frames")
    changed = bytearray()
    copied = 0
    for opcode, _, position in pickletools.genops(pickled):
        if position is not None and opcode.name in ("NEWFALSE", "NEWTRUE"):
            changed += pickled[copied:position]
            changed += b"K\x01" if opcode.name == "NEWTRUE" else b"K\x00"
            copied = position + 1
    changed += pickled[copied:]
    return bytes(changed)


def _wide(pickled: bytes) -> bytes:
    """Return a pickle of protocol 3 with the widest opcode for each string, bytes and memo.

    pickle writes ``BINUNICODE8`` and ``BINBYTES8`` only from 4 GiB on and ``LONG_BINPUT``
    and ``LONG_BINGET`` from 256 memoized objects on, but reads them at any size.

    Raises:
        ValueError: If the pickle has frames, whose lengths the change would break.
    """
    if pickled[1] > 3:
        raise ValueError("a pickle of protocol 4 or 5 has frames")
    # The new opcode and the bytes of the length or index as the old opcode writes it.
    wide = {
        "BINUNICODE": (b"\x8d", 4, 8),
        "BINBYTES": (b"\x8e", 4, 8),
        "SHORT_BINBYTES": (b"\x8e", 1, 8),
        "BINPUT": (b"r", 1, 4),
        "BINGET": (b"j", 1, 4),
    }
    changed = bytearray()
    copied = 0
    for opcode, _, position in pickletools.genops(pickled):
        if position is None or opcode.name not in wide:
            continue
        code, old_size, new_size = wide[opcode.name]
        number = pickled[position + 1 : position + 1 + old_size]
        changed += pickled[copied:position] + code + number + bytes(new_size - old_size)
        copied = position + 1 + old_size
    changed += pickled[copied:]
    return bytes(changed)


# --------------------------------------------------------------------------------------
# Grid interpolation: pickles put together by hand
# --------------------------------------------------------------------------------------
def _plain(value: Any) -> bytes:
    """Return the opcodes of a plain Python value as protocol 3 writes it, without frames."""
    return pickle.dumps(value, protocol=3)[2:-1]


def _global(module: str, name: str) -> bytes:
    """Return the opcode ``GLOBAL`` of a name."""
    return b"c" + module.encode() + b"\n" + name.encode() + b"\n"


def _tuple(*items: bytes) -> bytes:
    """Return the opcodes of a tuple of objects given by their opcodes."""
    return b"(" + b"".join(items) + b"t"


_RECONSTRUCT = _global("numpy._core.multiarray", "_reconstruct")
_NDARRAY = _global("numpy", "ndarray")
_DTYPE = _global("numpy", "dtype")
_STAND_IN = _global("scipy.interpolate._rgi", "RegularGridInterpolator")
_ASARRAY = _global("scipy._lib.array_api_compat.numpy", "asarray")
_INSTANCE = _STAND_IN + b")\x81"
# The state numpy pickles for a dtype of a number: version, byte order, subarray, names,
# fields, element size, alignment, flags.
_DTYPE_STATE: tuple[Any, ...] = (3, "<", None, None, None, -1, -1, 0)


def _dtype(
    code: str = "f8",
    state: Optional[tuple[Any, ...]] = _DTYPE_STATE,
    arguments: Optional[bytes] = None,
) -> bytes:
    """Return the opcodes of ``numpy.dtype(code, False, True)`` with a state.

    Args:
        code: The type string.
        state: The state for ``__setstate__``; None leaves it out.
        arguments: The opcodes of the arguments of ``numpy.dtype`` instead of the usual
            ``(code, False, True)``.
    """
    if arguments is None:
        arguments = _tuple(_plain(code), _plain(False), _plain(True))
    pickled = _DTYPE + arguments + b"R"
    if state is not None:
        pickled += _plain(state) + b"b"
    return pickled


def _array(
    values: np.ndarray,
    *,
    version: Optional[bytes] = None,
    shape: Optional[bytes] = None,
    dtype: Optional[bytes] = None,
    order: Optional[bytes] = None,
    data: Optional[bytes] = None,
    reconstruct: Optional[bytes] = None,
    state: Optional[bytes] = None,
    build: bool = True,
) -> bytes:
    """Return the opcodes numpy pickles an array with, parts of them replaced.

    Args:
        values: The array.
        version: The opcodes of the version of the state instead of ``1``.
        shape: The opcodes of the shape of the state.
        dtype: The opcodes of the dtype of the state.
        order: The opcodes of the order of the state instead of ``False``.
        data: The opcodes of the data of the state.
        reconstruct: The opcodes of the arguments of ``_reconstruct`` instead of
            ``(numpy.ndarray, (0,), b"b")``.
        state: The opcodes of the whole state.
        build: False leaves the state out.
    """
    if reconstruct is None:
        reconstruct = _tuple(_NDARRAY, _plain((0,)), _plain(b"b"))
    pickled = _RECONSTRUCT + reconstruct + b"R"
    if not build:
        return pickled
    if state is None:
        byte_order = "<" if values.dtype.str[0] == "=" else values.dtype.str[0]
        state = _tuple(
            _plain(1) if version is None else version,
            _plain(values.shape) if shape is None else shape,
            _dtype(values.dtype.str[1:], (3, byte_order, *_DTYPE_STATE[2:]))
            if dtype is None
            else dtype,
            _plain(False) if order is None else order,
            _plain(_settled(values).tobytes()) if data is None else data,
        )
    return pickled + state + b"b"


_AXES = (np.array([0.0, 1.0, 3.0]), np.array([0.0, 2.0, 5.0, 6.0]))
_TABLE = np.arange(12.0).reshape(3, 4) / 8.0 - 0.25


def _interpolator(**items: Optional[bytes]) -> bytes:
    """Return a pickle of protocol 3 of the stand-in with a state given by opcodes.

    Args:
        **items: The opcodes of items of the state that replace the usual ones (a linear
            interpolator of ``_TABLE`` on ``_AXES`` with the fill value 7.25); None leaves
            the item out.
    """
    state: dict[str, Optional[bytes]] = {
        "method": _plain("linear"),
        "bounds_error": _plain(False),
        "fill_value": _plain(7.25),
        "_grid": _tuple(_array(_AXES[0]), _array(_AXES[1])),
        "_values": _array(_TABLE),
    }
    state.update(items)
    body = b"".join(_plain(key) + value for key, value in state.items() if value is not None)
    return b"\x80\x03" + _INSTANCE + b"}(" + body + b"ub."


def _values_with(**changes: Any) -> bytes:
    """Return a pickle whose values are ``_TABLE`` with parts of its opcodes replaced."""
    return _interpolator(_values=_array(_TABLE, **changes))


def _long_doubles() -> np.ndarray:
    """Return 24 x87 long doubles that show how numpy converts them to doubles.

    Each is given by sign, exponent and the 64 bits of the mantissa with its integer bit:
    values that round to even, up and down, overflow by rounding, the subnormal doubles,
    infinity, NaN, and patterns that are no numbers (the integer bit is not set).
    """
    one = 1 << 63
    top = ((1 << 53) - 1) << 11
    patterns = [
        (0, 0, 0),
        (1, 0, 0),
        (0, 0, 1),
        (0, 0, one),
        (0, 1, one),
        (0, 5, 0),
        (0, 16383, one),
        (0, 16383, one | 1),
        (0, 16383, one | (1 << 10)),
        (1, 16383, one | (1 << 10) | 1),
        (0, 16383, one | (3 << 10)),
        (0, 16383, (1 << 64) - 1),
        (0, 16383, 1 << 62),
        (0, 0x7FFF, one),
        (1, 0x7FFF, one),
        (0, 0x7FFF, 0),
        (0, 0x7FFF, 3 << 62),
        (0, 16383 + 1024, one),
        (1, 16383 + 1023, top | (1 << 10)),
        (0, 16383 + 1023, top | ((1 << 10) - 1)),
        (0, 16383 - 1075, one),
        (1, 16383 - 1075, one | 1),
        (0, 16383 - 1030, one | (0x1FF << 2)),
        (0, 16383 - 1023, (1 << 64) - 1),
    ]
    raw = b"".join(
        mantissa.to_bytes(8, "little") + ((sign << 15) | exponent).to_bytes(2, "little") + bytes(6)
        for sign, exponent, mantissa in patterns
    )
    return np.frombuffer(raw, dtype="<f16").reshape(3, 8).copy()


def _pickled_table(values: np.ndarray, protocol: int, fill_value: Any = 0.0) -> bytes:
    """Return the pickle of a scipy interpolator with the values as they are given.

    The axes count the rows and columns; the values keep their dtype, byte order and memory
    order (scipy's constructor would convert some of them).
    """
    rows, columns = values.shape
    interpolator = RegularGridInterpolator(
        (np.arange(float(rows)), np.arange(float(columns))),
        np.zeros((rows, columns)),
        method="linear",
        bounds_error=False,
        fill_value=_settled(fill_value),
    )
    interpolator._values = _settled(values)
    return pickle.dumps(interpolator, protocol=protocol)


def _dtype_cases() -> list[Case]:
    """Return the cases of tables with values of every dtype of a number."""
    rng = _rng(10)
    half = rng.integers(0, 1 << 16, 24).astype(np.uint16)
    half[:12] = [0, 0x8000, 1, 0x3FF, 0x400, 0x7BFF, 0x7C00, 0xFC00, 0x7C01, 0xFE00, 0x3C01, 0xC000]
    single = rng.standard_normal(24).astype(np.float32)
    single[:4] = np.array([0x7F800001, 0xFFC00000, 0x00000001, 0x80000000], dtype="u4").view("f4")
    long_doubles = _long_doubles()
    tables: dict[str, np.ndarray] = {
        "f2": half.view(np.float16).reshape(3, 8),
        "f4": single.reshape(3, 8),
        "f16": long_doubles,
        "c8": (rng.standard_normal((3, 8)) + 1j * rng.standard_normal((3, 8))).astype("c8"),
        "c16": rng.standard_normal((3, 8)) + 1j * rng.standard_normal((3, 8)),
        "c32": (long_doubles + 1j * long_doubles[::-1]).astype("c32"),
    }
    dtypes = Case(
        "scipy/gridinterpolator/load_grid_interpolator_dtypes",
        load_grid_interpolator,
        "load_grid_interpolator on pickles of scipy interpolators whose values have the "
        "dtypes float16, float32, the x87 long double and the three complex ones, in both "
        "byte orders, row-major and column-major, as protocols 3 and 4 write them. The "
        "reference converts all of them to float64: a complex number to its real part, a "
        "long double rounded to the nearest double. The values hold every special pattern "
        "of float16, float32 NaNs, long doubles that round to even, up, down, to infinity "
        "and to subnormal doubles and patterns that are no numbers, and standard normal "
        f"numbers of default_rng([{SEED}, 10]). Also the tables of dtype f2, f16, c8 and "
        "c16 that scipy's own constructor stores, and axes of these dtypes. Also tables "
        "whose dtype carries metadata (np.dtype(code, metadata={'unit': 'W'}) for f8, f4, "
        "c16 and >f8), which numpy writes as the ninth item of a dtype state of version 4.",
    )
    with warnings.catch_warnings():
        # Complex values lose their imaginary part, invalid long doubles become NaN.
        warnings.simplefilter("ignore")
        for code, table in tables.items():
            for byte_order in "<>":
                for memory_order in _MEMORY_ORDERS:
                    values = np.asarray(table.astype(byte_order + code), order=memory_order)
                    for protocol in (3, 4):
                        dtypes.call(
                            f"{byte_order}{code}, order {memory_order}, protocol {protocol}",
                            _pickled_table(values, protocol),
                        )
        for code in ("f2", "f16", "c8", "c16"):
            for byte_order in "<>":
                for memory_order in _MEMORY_ORDERS:
                    values = np.arange(12.0).reshape(3, 4).astype(byte_order + code)
                    constructed = RegularGridInterpolator(
                        (np.arange(3.0), np.arange(4.0)),
                        _settled(np.asarray(values, order=memory_order)),
                        bounds_error=False,
                        fill_value=0.0,
                    )
                    for protocol in (3, 4):
                        dtypes.call(
                            f"scipy's constructor: {byte_order}{code}, order {memory_order}, "
                            f"protocol {protocol}",
                            pickle.dumps(constructed, protocol=protocol),
                        )
        for code in ("f8", "f4", "c16", ">f8"):
            with_metadata = np.array(
                [[0.25, -0.0], [1.0, 2.0]], dtype=np.dtype(code, metadata={"unit": "W"})
            )
            constructed = RegularGridInterpolator(
                (np.arange(2.0), np.arange(2.0)), with_metadata, bounds_error=False, fill_value=0.0
            )
            for protocol in (3, 4):
                dtypes.call(
                    f"{code} with metadata, protocol {protocol}",
                    pickle.dumps(constructed, protocol=protocol),
                )
        for code in ("f2", ">f2", "f16", ">f16", "c16", ">c8", "c32", ">i2", ">u8", "?"):
            dtypes.call(
                f"axes of dtype {code}",
                _pickled_interpolator(
                    _grid=(_AXES[0].astype(code), np.array([0, 1, 5, 6]).astype(code))
                ),
            )
    return [dtypes]


def _fill_cases() -> list[Case]:
    """Return the cases of fill values that are integers of 64 bits and arrays."""
    rng = _rng(11)
    fills: list[tuple[str, Any]] = [
        ("2**63", 2**63),
        ("2**64 - 1", 2**64 - 1),
        ("-2**63", -(2**63)),
        ("2**63 + 2**10 + 1", 2**63 + 2**10 + 1),
        ("an array without dimension", np.array(3.5)),
        ("an array of one element", np.array([3.5])),
        ("an integer array without dimension", np.array(3)),
        ("a bool array of one element", np.array([True])),
        ("a float16 array without dimension", np.array(2.5, dtype="f2")),
        ("a big-endian float32 array of one element", np.array([-0.1], dtype=">f4")),
        ("a long double array without dimension", np.array("0.1", dtype="f16")),
        ("an uint64 array of 2**63", np.array([2**63], dtype="u8")),
        ("an int8 array without dimension", np.array(-7, dtype="i1")),
        ("an array of NaN", np.array([np.nan])),
        ("an array of -0.0", np.array(-0.0)),
        ("a list of one float", [3.5]),
        ("a tuple of one float", (3.5,)),
        ("a list of one integer", [3]),
        ("a list of True", [True]),
        ("a list of 2**64 - 1", [2**64 - 1]),
        ("a list of -2**63", [-(2**63)]),
        ("a list of -0.0", [-0.0]),
        ("a list of NaN", [np.nan]),
        ("a list of an array without dimension", [np.array(3.5)]),
        ("a tuple of an array without dimension", (np.array(3.5),)),
        ("a list of an array of -0.0", [np.array(-0.0)]),
        ("a tuple of a big-endian int16 array", (np.array(3, dtype=">i2"),)),
    ]
    loaded = Case(
        "scipy/gridinterpolator/load_grid_interpolator_fills",
        load_grid_interpolator,
        "load_grid_interpolator on pickles of scipy interpolators whose fill value is an "
        "integer from -2**63 to 2**64 - 1, an array of one number with or without a "
        "dimension (dtypes bool, int8, uint64, float16, float32 big-endian, float64 and "
        "long double), or a list or tuple of one such Python number or of one such array "
        "without dimension. Both backends of the "
        "reference store that number at points outside.",
    )
    evaluated = Case(
        "scipy/gridinterpolator/switchable_grid_interpolator_table_fills",
        switchable_grid_interpolator_table,
        "The tables of scipy/gridinterpolator/load_grid_interpolator_fills evaluated with "
        "both backends of SwitchableGridInterpolator at points inside and outside the grid "
        f"(uniform random numbers of default_rng([{SEED}, 11]), the corners, NaN).",
    )
    xi = np.vstack(
        [
            np.column_stack([rng.uniform(-1.0, 4.0, 40), rng.uniform(-1.0, 7.0, 40)]),
            np.array([[0.0, 0.0], [3.0, 6.0], [2.0, 2.0], [9.0, 9.0], [np.nan, 1.0], [-1.0, 1.0]]),
        ]
    )
    for label, fill_value in fills:
        pickled = _pickled_interpolator(fill_value=fill_value)
        loaded.call(label, pickled)
        loaded.call(f"{label}, protocol 3", _pickled_interpolator(3, fill_value=fill_value))
        for backend in ("scipy", "numpy"):
            evaluated.sweep(f"{backend}: {label}", ("xi",), pickled, backend, xi)
    return [loaded, evaluated]


def _state_cases() -> list[Case]:
    """Return the cases of array and dtype states that numpy checks."""
    data = _TABLE.tobytes()
    state = _DTYPE_STATE
    big = (3, ">", *state[2:])
    ndarray_state: list[tuple[str, bytes]] = [
        ("the usual state", _values_with()),
        ("version 0", _values_with(version=_plain(0))),
        ("version 2", _values_with(version=_plain(2))),
        ("version -1", _values_with(version=_plain(-1))),
        ("version True", _values_with(version=_plain(True))),
        ("version 2**31", _values_with(version=_plain(2**31))),
        ("version 2**70", _values_with(version=_plain(2**70))),
        ("version None", _values_with(version=_plain(None))),
        ("version 1.0", _values_with(version=_plain(1.0))),
        ("shape with a negative length", _values_with(shape=_plain((-3, 4)))),
        ("shape with a float", _values_with(shape=_plain((3.0, 4)))),
        ("shape with True", _values_with(shape=_plain((True, 12)))),
        ("shape with None", _values_with(shape=_plain((None, 4)))),
        ("shape with a string", _values_with(shape=_plain(("3", 4)))),
        ("shape a list", _values_with(shape=_plain([3, 4]))),
        ("shape with 2**63", _values_with(shape=_plain((2**63, 4)))),
        ("shape with 2**100", _values_with(shape=_plain((2**100, 4)))),
        ("shape with -2**63", _values_with(shape=_plain((-(2**63), 4)))),
        ("shape with -2**63 - 1", _values_with(shape=_plain((-(2**63) - 1, 4)))),
        ("shape (2**62, 4)", _values_with(shape=_plain((2**62, 4)))),
        ("shape (2**61,)", _values_with(shape=_plain((2**61,)))),
        ("shape (2**60,)", _values_with(shape=_plain((2**60,)))),
        ("shape (2**32, 2**32)", _values_with(shape=_plain((2**32, 2**32)))),
        ("shape (2**31, 2**31, 0)", _values_with(shape=_plain((2**31, 2**31, 0)))),
        ("shape (2**62, 2, 0)", _values_with(shape=_plain((2**62, 2, 0)))),
        ("shape (0, 2**62, 2**62)", _values_with(shape=_plain((0, 2**62, 2**62)))),
        ("shape (0, 4) with data", _values_with(shape=_plain((0, 4)))),
        ("shape (0, 4) without data", _values_with(shape=_plain((0, 4)), data=_plain(b""))),
        ("shape () of one number", _values_with(shape=_plain(()), data=_plain(bytes(8)))),
        ("shape (12,)", _values_with(shape=_plain((12,)))),
        ("shape (2, 6)", _values_with(shape=_plain((2, 6)))),
        ("shape (3, 4, 1)", _values_with(shape=_plain((3, 4, 1)))),
        ("shape (1, 3, 4)", _values_with(shape=_plain((1, 3, 4)))),
        ("shape of 33 dimensions", _values_with(shape=_plain((1,) * 31 + (3, 4)))),
        ("shape of 64 dimensions", _values_with(shape=_plain((1,) * 62 + (3, 4)))),
        ("a negative length, then a float", _values_with(shape=_plain((-3, 4.0)))),
        ("a negative length, then 2**63", _values_with(shape=_plain((-3, 2**63)))),
        ("2**62 twice, then a negative length", _values_with(shape=_plain((2**62, 4, -1)))),
        ("a negative length and version 2", _values_with(shape=_plain((-3, 4)), version=_plain(2))),
        (
            "a negative length and no data",
            _values_with(shape=_plain((-3, 4)), data=_plain(None)),
        ),
        (
            "too many elements and no data",
            _values_with(shape=_plain((2**62, 4)), data=_plain(None)),
        ),
        ("version 2 and no data", _values_with(version=_plain(2), data=_plain(None))),
        ("another shape and no data", _values_with(shape=_plain((5, 5)), data=_plain(None))),
        ("dtype None", _values_with(dtype=_plain(None))),
        ("dtype a string", _values_with(dtype=_plain("f8"))),
        ("dtype the class", _values_with(dtype=_DTYPE)),
        ("order None", _values_with(order=_plain(None))),
        ("order 2", _values_with(order=_plain(2))),
        ("order -1", _values_with(order=_plain(-1))),
        ("order a string", _values_with(order=_plain("x"))),
        ("order a list", _values_with(order=_plain([]))),
        ("order 0.0", _values_with(order=_plain(0.0))),
        ("order 2**70", _values_with(order=_plain(2**70))),
        ("data a string of latin-1", _values_with(data=_plain(data.decode("latin1")))),
        ("data a string beyond latin-1", _values_with(data=_plain("Ā" * 96))),
        ("data a short string", _values_with(data=_plain("abc"))),
        ("data None", _values_with(data=_plain(None))),
        ("data a list", _values_with(data=_plain([0.0] * 12))),
        ("data one byte short", _values_with(data=_plain(bytes(95)))),
        ("data one byte long", _values_with(data=_plain(bytes(97)))),
        ("data a bytearray", _values_with(data=b"\x96" + (96).to_bytes(8, "little") + data)),
        (
            "a state without version",
            _values_with(state=_tuple(_plain((3, 4)), _dtype(), _plain(False), _plain(data))),
        ),
        (
            "a state of six items",
            _values_with(
                state=_tuple(
                    _plain(1), _plain((3, 4)), _dtype(), _plain(False), _plain(data), _plain(None)
                )
            ),
        ),
        ("a state of three items", _values_with(state=_tuple(_plain(1), _plain((3, 4)), _dtype()))),
        ("an empty state", _values_with(state=_plain(()))),
        (
            "a state that is a list",
            _values_with(
                state=b"](" + _plain(1) + _plain((3, 4)) + _dtype() + b"\x89" + _plain(data) + b"e"
            ),
        ),
        ("a state that is None", _values_with(state=_plain(None))),
        ("a state that is a dict", _values_with(state=_plain({}))),
        ("a state that is a float", _values_with(state=_plain(1.5))),
        ("a state that is an integer", _values_with(state=_plain(7))),
        (
            "a second state",
            _interpolator(
                _values=_array(_TABLE)
                + _tuple(_plain(1), _plain((2, 6)), _dtype(), _plain(False), _plain(data))
                + b"b"
            ),
        ),
        ("values without a state", _values_with(build=False)),
        ("a grid without a state", _interpolator(_grid=_array(_TABLE, build=False))),
        (
            "a grid of shape (2, 0) without a state",
            _interpolator(
                _grid=_array(
                    _TABLE, build=False, reconstruct=_tuple(_NDARRAY, _plain((2, 0)), _plain(b"b"))
                )
            ),
        ),
        (
            "values of shape (0, 4) without a state",
            _values_with(build=False, reconstruct=_tuple(_NDARRAY, _plain((0, 4)), _plain(b"b"))),
        ),
    ]
    reconstruct: list[tuple[str, bytes]] = [
        ("shape (-1,)", _tuple(_NDARRAY, _plain((-1,)), _plain(b"b"))),
        ("shape (2**63,)", _tuple(_NDARRAY, _plain((2**63,)), _plain(b"b"))),
        ("shape (2**32, 2**32)", _tuple(_NDARRAY, _plain((2**32, 2**32)), _plain(b"b"))),
        ("shape (2**62, 2) of f8", _tuple(_NDARRAY, _plain((2**62, 2)), _plain(b"f8"))),
        ("shape (0, 2**62, 2**62)", _tuple(_NDARRAY, _plain((0, 2**62, 2**62)), _plain(b"b"))),
        ("shape (2**62, 2**62, 0)", _tuple(_NDARRAY, _plain((2**62, 2**62, 0)), _plain(b"b"))),
        ("shape (2**62, 2**62, -1)", _tuple(_NDARRAY, _plain((2**62, 2**62, -1)), _plain(b"b"))),
        ("shape (-1, 2**62, 2**62)", _tuple(_NDARRAY, _plain((-1, 2**62, 2**62)), _plain(b"b"))),
        ("shape of 65 dimensions", _tuple(_NDARRAY, _plain((0,) * 65), _plain(b"b"))),
        ("shape of 64 dimensions", _tuple(_NDARRAY, _plain((0,) * 64), _plain(b"b"))),
        ("shape 0", _tuple(_NDARRAY, _plain(0), _plain(b"b"))),
        ("shape None", _tuple(_NDARRAY, _plain(None), _plain(b"b"))),
        ("shape ()", _tuple(_NDARRAY, _plain(()), _plain(b"b"))),
        ("shape [0]", _tuple(_NDARRAY, _plain([0]), _plain(b"b"))),
        ("shape (0.0,)", _tuple(_NDARRAY, _plain((0.0,)), _plain(b"b"))),
        ("shape (True,)", _tuple(_NDARRAY, _plain((True,)), _plain(b"b"))),
        ("shape ('a',)", _tuple(_NDARRAY, _plain(("a",)), _plain(b"b"))),
        ("shape (None,)", _tuple(_NDARRAY, _plain((None,)), _plain(b"b"))),
        ("dtype b'f8'", _tuple(_NDARRAY, _plain((0,)), _plain(b"f8"))),
        ("dtype 'b'", _tuple(_NDARRAY, _plain((0,)), _plain("b"))),
        ("dtype None", _tuple(_NDARRAY, _plain((0,)), _plain(None))),
        ("dtype 5", _tuple(_NDARRAY, _plain((0,)), _plain(5))),
        ("dtype a dtype", _tuple(_NDARRAY, _plain((0,)), _dtype())),
        ("the class numpy.dtype", _tuple(_DTYPE, _plain((0,)), _plain(b"b"))),
        ("the stand-in class", _tuple(_STAND_IN, _plain((0,)), _plain(b"b"))),
        ("None as the class", _tuple(_plain(None), _plain((0,)), _plain(b"b"))),
        ("_reconstruct as the class", _tuple(_RECONSTRUCT, _plain((0,)), _plain(b"b"))),
        ("an array as the class", _tuple(_array(_TABLE), _plain((0,)), _plain(b"b"))),
        ("a dtype as the class", _tuple(_dtype(), _plain((0,)), _plain(b"b"))),
        ("an instance as the class", _tuple(_INSTANCE, _plain((0,)), _plain(b"b"))),
        ("the class and a negative length", _tuple(_plain(None), _plain((-1,)), _plain(b"b"))),
        ("the class numpy.dtype and shape None", _tuple(_DTYPE, _plain(None), _plain(b"b"))),
        ("two arguments", _tuple(_NDARRAY, _plain((0,)))),
        ("four arguments", _tuple(_NDARRAY, _plain((0,)), _plain(b"b"), _plain(None))),
        ("no arguments", _plain(())),
        ("arguments that are a list", _plain([1, 2, 3])),
        ("arguments that are None", _plain(None)),
    ]
    dtype_arguments: list[tuple[str, bytes]] = [
        ("('f8',)", _tuple(_plain("f8"))),
        ("('f8', True, True)", _tuple(_plain("f8"), _plain(True), _plain(True))),
        ("(b'f8', False, True)", _tuple(_plain(b"f8"), _plain(False), _plain(True))),
        ("('float64', False, True)", _tuple(_plain("float64"), _plain(False), _plain(True))),
        ("('d', False, True)", _tuple(_plain("d"), _plain(False), _plain(True))),
        ("('<f8', False, True)", _tuple(_plain("<f8"), _plain(False), _plain(True))),
        ("('=f8', False, True)", _tuple(_plain("=f8"), _plain(False), _plain(True))),
        ("('|f8', False, True)", _tuple(_plain("|f8"), _plain(False), _plain(True))),
        ("('f8', 0, 1)", _tuple(_plain("f8"), _plain(0), _plain(1))),
        ("('f4', False, True)", _tuple(_plain("f4"), _plain(False), _plain(True))),
        ("('i8', False, True)", _tuple(_plain("i8"), _plain(False), _plain(True))),
        ("('g', False, True)", _tuple(_plain("g"), _plain(False), _plain(True))),
        ("(None, False, True)", _tuple(_plain(None), _plain(False), _plain(True))),
        ("(3,)", _tuple(_plain(3))),
        ("()", _plain(())),
        ("a dtype", _tuple(_dtype(), _plain(False), _plain(True))),
        ("a list", _plain(["f8"])),
    ]
    dtype_state: list[tuple[str, Any]] = [
        ("version 99", (99, *state[1:])),
        ("version 5", (5, *state[1:])),
        ("version 4", (4, *state[1:])),
        ("version 2", (2, *state[1:])),
        ("version 0", (0, *state[1:])),
        ("version -1", (-1, *state[1:])),
        ("version True", (True, *state[1:])),
        ("version None", (None, *state[1:])),
        ("version 1.5", (1.5, *state[1:])),
        ("version a string", ("3", *state[1:])),
        ("version 2**40", (2**40, *state[1:])),
        ("version -2**40", (-(2**40), *state[1:])),
        ("version 2**70", (2**70, *state[1:])),
        ("byte order >", big),
        ("byte order =", (3, "=", *state[2:])),
        ("byte order |", (3, "|", *state[2:])),
        ("byte order x", (3, "x", *state[2:])),
        ("byte order ''", (3, "", *state[2:])),
        ("byte order '<<'", (3, "<<", *state[2:])),
        ("byte order None", (3, None, *state[2:])),
        ("byte order b'<'", (3, b"<", *state[2:])),
        ("byte order b'>'", (3, b">", *state[2:])),
        ("byte order 60", (3, 60, *state[2:])),
        ("version 99 and byte order None", (99, None, *state[2:])),
        ("seven items", state[:7]),
        ("nine items", (*state, None)),
        ("three items", state[:3]),
        ("no items", ()),
        ("element size 4", (3, "<", None, None, None, 4, -1, 0)),
        ("alignment 1", (3, "<", None, None, None, -1, 1, 0)),
    ]
    states = Case(
        "scipy/gridinterpolator/load_grid_interpolator_states",
        load_grid_interpolator,
        "load_grid_interpolator on pickles put together by hand (protocol 3) whose values "
        "are an array with a changed state: the checks of ndarray.__setstate__ in their "
        "order (the form of the state, its version, the lengths of the shape, the number "
        "of bytes, the data), of numpy._core.multiarray._reconstruct (its arguments, the "
        "class, the shape, the dtype, the size), of numpy.dtype and of dtype.__setstate__ "
        "(version, byte order), each with the exception of numpy and its message. Also "
        "states that numpy accepts: without version, as a list, with the data as a "
        "latin-1 string, set twice, a byte order set after the array was built.",
    )
    for label, pickled in ndarray_state:
        states.call(f"ndarray state: {label}", pickled)
    for label, arguments in reconstruct:
        states.call(f"_reconstruct: {label}", _values_with(reconstruct=arguments))
    for label, arguments in dtype_arguments:
        states.call(f"dtype{label}", _values_with(dtype=_dtype(arguments=arguments)))
    for label, items in dtype_state:
        states.call(f"dtype state: {label}", _values_with(dtype=_dtype(state=items)))
    big_endian = _TABLE.astype(">f8")
    for label, pickled in (
        ("dtype('>f8') without a state", _values_with(dtype=_dtype(">f8", None))),
        ("dtype('f8') without a state", _values_with(dtype=_dtype("f8", None))),
        (
            "dtype('>f8') with the byte order |",
            _values_with(dtype=_dtype(">f8", (3, "|", *state[2:]))),
        ),
        ("dtype('>f8') with the byte order <", _values_with(dtype=_dtype(">f8"))),
        (
            "a dtype state > and then <",
            _values_with(dtype=_dtype(state=big) + _plain(state) + b"b"),
        ),
        ("a dtype state < and then >", _values_with(dtype=_dtype() + _plain(big) + b"b")),
        ("big-endian values", _interpolator(_values=_array(big_endian))),
        (
            "int8 values with the byte order >",
            _values_with(dtype=_dtype("i1", big), data=_plain(bytes(range(12)))),
        ),
        ("bool values", _interpolator(_values=_array(_TABLE > 0.5))),
        (
            "the byte order > set after the array was built",
            # The dtype is memoized at index 77 before the state, and built again later.
            _interpolator(
                _values=_array(_TABLE, dtype=_dtype() + b"q\x4d"),
                later=b"h\x4d" + _plain(big) + b"b",
            ),
        ),
        (
            "the byte order < set after a big-endian array was built",
            _interpolator(
                _values=_array(big_endian, dtype=_dtype(state=big) + b"q\x4d"),
                later=b"h\x4d" + _plain(state) + b"b",
            ),
        ),
    ):
        states.call(label, pickled)
    return [states]


def _opcode_cases() -> list[Case]:
    """Return the cases of opcodes Python's unpickler runs before the reference rejects."""
    proto = b"\x80\x04"
    most = b"\xff" * 8

    def size(value: int) -> bytes:
        return value.to_bytes(8, "little")

    self_list: list[Any] = []
    self_list.extend([self_list, 1.5, self_list])
    self_dict: dict[str, Any] = {}
    self_dict["a"] = self_dict
    array = _array(_TABLE)
    pickles: list[tuple[str, bytes]] = [
        ("STACK_GLOBAL of None and None", b"NN\x93."),
        ("STACK_GLOBAL of a string and None", _plain("os") + b"N\x93."),
        ("STACK_GLOBAL of None and a string", b"N" + _plain("os") + b"\x93."),
        ("STACK_GLOBAL of bytes", _plain(b"os") + _plain(b"system") + b"\x93."),
        ("STACK_GLOBAL of an integer and a string", b"K\x01" + _plain("os") + b"\x93."),
        ("STACK_GLOBAL of one object", b"N\x93."),
        ("STACK_GLOBAL on an empty stack", b"\x93."),
        ("STACK_GLOBAL on a mark", b"(N\x93."),
        ("STACK_GLOBAL of numpy.dtype", _plain("numpy") + _plain("dtype") + b"\x93."),
        ("STACK_GLOBAL of a dotted name", _plain("numpy") + _plain("ndarray.shape") + b"\x93."),
        ("FRAME of 2**64 - 1 bytes", proto + b"\x95" + most),
        ("FRAME of 2**63 bytes", proto + b"\x95" + size(2**63)),
        ("FRAME of 2**63 - 1 bytes", proto + b"\x95" + size(2**63 - 1)),
        ("FRAME of 2**63 - 9 bytes", proto + b"\x95" + size(2**63 - 9)),
        ("FRAME of 2**63 - 8 bytes", proto + b"\x95" + size(2**63 - 8)),
        ("FRAME of 2**62 bytes", proto + b"\x95" + size(2**62)),
        ("FRAME of 5 bytes with 2", proto + b"\x95" + size(5) + b"N."),
        ("FRAME of 1 byte and more behind it", proto + b"\x95" + size(1) + b"N."),
        ("FRAME of no bytes", proto + b"\x95" + size(0) + b"N."),
        ("FRAME in a FRAME", proto + b"\x95" + size(11) + b"\x95" + size(2) + b"N."),
        ("FRAME that ends before an argument", proto + b"\x95" + size(1) + b"K\x01."),
        ("FRAME that ends in an argument", proto + b"\x95" + size(4) + b"K\x01J\x02\x00\x00\x00."),
        (
            "FRAME that ends in an argument, with data behind",
            proto + b"\x95" + size(4) + b"K\x01J\x02\x03\x00\x00\x00.NNN.",
        ),
        ("FRAME that ends in a name", proto + b"\x95" + size(4) + b"cnumpy\ndtype\nos\n."),
        ("FRAME without the protocol", b"\x95" + most),
        ("FRAME with a cut length", proto + b"\x95\x01\x02"),
        ("BINBYTES8 of 2**64 - 1 bytes", b"\x8e" + most),
        ("BINBYTES8 of 2**63 bytes", b"\x8e" + size(2**63)),
        ("BINBYTES8 of 2**63 - 1 bytes", b"\x8e" + size(2**63 - 1)),
        ("BINBYTES8 of 2**63 - 33 bytes", b"\x8e" + size(2**63 - 33)),
        ("BINUNICODE8 of 2**64 - 1 bytes", b"\x8d" + most),
        ("BINUNICODE8 of 2**63 - 1 bytes", b"\x8d" + size(2**63 - 1)),
        ("BINUNICODE8 of 2**63 - 9 bytes", b"\x8d" + size(2**63 - 9)),
        ("BINUNICODE8 of 2**62 bytes", b"\x8d" + size(2**62)),
        ("BYTEARRAY8 of 2**64 - 1 bytes", b"\x96" + most),
        ("BYTEARRAY8 of 2**63 - 1 bytes", b"\x96" + size(2**63 - 1)),
        ("BYTEARRAY8 of two bytes", b"\x96" + size(2) + b"ab."),
        ("BINBYTES of 2**32 - 1 bytes", b"B" + b"\xff" * 4),
        ("BINUNICODE of 2**32 - 1 bytes", b"X" + b"\xff" * 4),
        ("LONG4 of a negative length", b"\x8b" + b"\xff" * 4),
        ("LONG4 of 2**31 - 1 bytes", b"\x8b\xff\xff\xff\x7f"),
        ("LONG4 of two bytes", b"\x8b\x02\x00\x00\x00\x00\x01."),
        ("LONG1 that is cut", b"\x8a\x05ab"),
        ("LONG1 of no bytes", b"\x8a\x00."),
        ("LONG_BINGET of 2**32 - 1", b"j" + b"\xff" * 4 + b"."),
        ("a set", pickle.dumps({1, 2}, protocol=4)),
        ("a frozenset", pickle.dumps(frozenset({1, 2}), protocol=4)),
        ("a set of a list", proto + b"\x8f(]\x90."),
        ("a set of a dict", proto + b"\x8f(}\x90."),
        ("a set of a set", proto + b"\x8f(\x8f\x90."),
        ("a set of a bytearray", proto + b"\x8f(\x96" + size(0) + b"\x90."),
        ("a set of a tuple of a list", proto + b"\x8f(]\x85\x90."),
        ("a set of an array", proto + b"\x8f(" + array + b"\x90."),
        ("a set of a dtype", proto + b"\x8f(" + _dtype() + b"\x90."),
        (
            "a set of the classes and an instance",
            proto
            + b"\x8f("
            + _NDARRAY
            + _DTYPE
            + _STAND_IN
            + _ASARRAY
            + _RECONSTRUCT
            + _INSTANCE
            + b"\x90.",
        ),
        ("a set of a frozenset", proto + b"\x8f((K\x01\x91\x90."),
        ("a frozenset of a list", proto + b"(]\x91."),
        ("ADDITEMS on a list", proto + b"](N\x90."),
        ("ADDITEMS on None", proto + b"N(N\x90."),
        ("ADDITEMS on a dict", proto + b"}(N\x90."),
        ("ADDITEMS on a frozenset", proto + b"(\x91(N\x90."),
        ("ADDITEMS on an array", proto + array + b"(N\x90."),
        ("ADDITEMS on the stand-in class", proto + _STAND_IN + b"(N\x90."),
        ("ADDITEMS of nothing on a list", proto + b"](\x90."),
        ("ADDITEMS without a mark", proto + b"\x8fN\x90."),
        ("ADDITEMS on an empty stack", proto + b"(N\x90."),
        ("FROZENSET without a mark", proto + b"\x91."),
        ("a dict with a list as a key", b"}]Ns."),
        ("a dict with a dict as a key", b"}}Ns."),
        ("a dict with a tuple of a list as a key", b"}]\x85Ns."),
        ("a dict with an array as a key", b"}" + array + b"Ns."),
        (
            "a dict with a dtype, a class and an instance as keys",
            b"}(" + _dtype() + b"N" + _NDARRAY + b"N" + _INSTANCE + b"Nu.",
        ),
        ("SETITEMS with a list as a key", b"}(]Nu."),
        ("SETITEMS with a list as the second key", b"}(NN]Nu."),
        ("SETITEMS of one object", b"}(Nu."),
        ("SETITEMS of three objects", b"}(NNNu."),
        ("SETITEMS of nothing on a list", b"](u."),
        ("SETITEMS on an empty stack", b"(NNu."),
        ("SETITEM on None", b"NNNs."),
        ("SETITEM on a tuple", b")NNs."),
        ("SETITEM on a set", proto + b"\x8fNNs."),
        ("SETITEM on a string", _plain("ab") + b"NNs."),
        ("SETITEM on an instance", _INSTANCE + b"NNs."),
        ("SETITEM on the stand-in class", _STAND_IN + b"NNs."),
        ("SETITEM on a dtype", _dtype() + b"NNs."),
        ("SETITEM on _reconstruct", _RECONSTRUCT + b"NNs."),
        ("SETITEM of two objects", b"NNs."),
        ("APPEND to None", b"NNa."),
        ("APPEND to a dict", b"}Na."),
        ("APPEND to a tuple", b")Na."),
        ("APPEND to a set", proto + b"\x8fNa."),
        ("APPEND to an array", array + b"Na."),
        ("APPEND to an instance", _INSTANCE + b"Na."),
        ("APPEND to the stand-in class", _STAND_IN + b"Na."),
        ("APPEND to the class numpy.ndarray", _NDARRAY + b"Na."),
        ("APPEND to the class numpy.dtype", _DTYPE + b"Na."),
        ("APPEND to a dtype", _dtype() + b"Na."),
        ("APPEND to asarray", _ASARRAY + b"Na."),
        ("APPEND to an integer", b"K\x01Na."),
        ("APPEND to a float", _plain(1.5) + b"Na."),
        ("APPEND to True", b"\x88Na."),
        ("APPEND to a string", _plain("ab") + b"Na."),
        ("APPEND to bytes", _plain(b"ab") + b"Na."),
        ("APPEND of one object", b"Na."),
        ("APPENDS to None", b"N(Ne."),
        ("APPENDS to a dict", b"}(Ne."),
        ("APPENDS of nothing to None", b"N(e."),
        ("APPENDS on an empty stack", b"(Ne."),
        ("a list that holds itself", pickle.dumps(self_list, protocol=4)),
        ("a dict that holds itself", pickle.dumps(self_dict, protocol=4)),
        ("a list that holds itself, protocol 3", pickle.dumps(self_list, protocol=3)),
        ("20000 nested lists", b"]" * 20000 + b"a" * 19999 + b"."),
        ("REDUCE of None with None", b"NNR."),
        ("REDUCE of None", b"N)R."),
        ("REDUCE of an integer", b"K\x01)R."),
        ("REDUCE of a string", _plain("a") + b")R."),
        ("REDUCE of a list", b"])R."),
        ("REDUCE of the stand-in class", _STAND_IN + b")R."),
        ("REDUCE of the stand-in class with an argument", _STAND_IN + b"K\x01\x85R."),
        ("REDUCE of the stand-in class with None", _STAND_IN + b"NR."),
        ("REDUCE of an instance", _INSTANCE + b")R."),
        ("REDUCE of an array", array + b")R."),
        ("REDUCE of a dtype", _dtype() + b")R."),
        ("REDUCE of numpy.ndarray without arguments", _NDARRAY + b")R."),
        ("REDUCE of asarray without arguments", _ASARRAY + b")R."),
        ("REDUCE of asarray with an array", _interpolator(_values=_ASARRAY + _tuple(array) + b"R")),
        ("REDUCE of one object", b"NR."),
        ("NEWOBJ of the stand-in class with an argument", _STAND_IN + b"K\x01\x85\x81."),
        ("NEWOBJ of the stand-in class with None", _STAND_IN + b"N\x81."),
        ("NEWOBJ of None", b"N)\x81."),
        ("NEWOBJ of asarray", _ASARRAY + b")\x81."),
        ("NEWOBJ of an instance", _INSTANCE + b")\x81."),
        ("NEWOBJ of None with None", b"NN\x81."),
        ("NEWOBJ of numpy.dtype without arguments", _DTYPE + b")\x81."),
        ("NEWOBJ of numpy.ndarray without arguments", _NDARRAY + b")\x81."),
        ("NEWOBJ of one object", b"N\x81."),
        ("NEWOBJ_EX of the stand-in class", proto + _STAND_IN + b")}\x92."),
        ("NEWOBJ_EX with a keyword", proto + _STAND_IN + b")}" + _plain("a") + b"Ns\x92."),
        ("NEWOBJ_EX of None", proto + b"N)}\x92."),
        ("NEWOBJ_EX with None as arguments", proto + _STAND_IN + b"N}\x92."),
        ("NEWOBJ_EX with None as keywords", proto + _STAND_IN + b")N\x92."),
        ("NEWOBJ_EX of None with None and None", proto + b"NNN\x92."),
        ("NEWOBJ_EX of two objects", proto + b"NN\x92."),
        (
            "BUILD twice on an instance",
            _INSTANCE + _plain({"method": "nearest"}) + b"b" + _plain({"method": "linear"}) + b"b.",
        ),
        ("BUILD on an empty stack", b"b."),
        ("BUILD of one object", b"Nb."),
        ("PERSID", b"Pabc\n."),
        ("BINPERSID", b"NQ."),
        ("BINPERSID on an empty stack", b"Q."),
        ("EXT1", b"\x82\x01."),
        ("EXT1 of 0", b"\x82\x00."),
        ("EXT2", b"\x83\x01\x02."),
        ("EXT4", b"\x84\x01\x00\x00\x01."),
        ("EXT4 of a negative code", b"\x84\xff\xff\xff\xff."),
        ("EXT4 that is cut", b"\x84\x01"),
        ("NEXT_BUFFER", b"\x80\x05\x97."),
        ("POP", b"NN0."),
        ("POP on an empty stack", b"0."),
        ("POP of a mark", b"(0N."),
        ("POP below a mark", b"N(00."),
        ("POP_MARK", b"N(NN1."),
        ("POP_MARK without a mark", b"N1."),
        ("DUP", b"N2."),
        ("DUP on an empty stack", b"2."),
        ("DUP on a mark", b"N(2."),
        ("GLOBAL without a newline", b"cos"),
        ("GLOBAL without a name", b"cos\n"),
        ("GLOBAL with a cut name", b"cos\nsys"),
        ("GLOBAL that is not UTF-8", b"c\xff\nx\n."),
        ("GLOBAL with a name that is not UTF-8", b"cos\n\xe2\x82\n."),
        ("GLOBAL with empty lines", b"c\n\n."),
        ("GLOBAL with an empty name", b"cos\n\n."),
        ("GLOBAL of a dotted name", b"cnumpy\ndtype.type\n."),
        ("BINUNICODE that starts with a byte that is no start", b"X\x01\x00\x00\x00\xff."),
        ("BINUNICODE of a high surrogate", b"X\x03\x00\x00\x00\xed\xa0\x80."),
        ("BINUNICODE of a low surrogate", b"X\x03\x00\x00\x00\xed\xb0\x80."),
        ("BINUNICODE of half a surrogate", b"X\x02\x00\x00\x00\xed\xa0."),
        ("BINUNICODE of a surrogate with a wrong byte", b"X\x03\x00\x00\x00\xed\xa0\x41."),
        ("BINUNICODE that ends in a sequence", b"X\x01\x00\x00\x00\xc3."),
        ("BINUNICODE that ends in a longer sequence", b"X\x03\x00\x00\x00a\xe2\x82."),
        ("SHORT_BINUNICODE with a wrong second byte", b"\x8c\x02\xc3\x28."),
        ("BINUNICODE with a wrong second byte", b"X\x04\x00\x00\x00ab\xe2\x28."),
        ("BINUNICODE with a wrong third byte", b"X\x05\x00\x00\x00ab\xe2\x82\x28."),
        ("BINUNICODE with a wrong fourth byte", b"X\x04\x00\x00\x00\xf0\x90\x80\x28."),
        ("BINUNICODE that is overlong", b"X\x02\x00\x00\x00\xc0\x80."),
        ("BINUNICODE of 0xf5", b"X\x04\x00\x00\x00\xf5\x80\x80\x80."),
        ("BINUNICODE of 0xf0 0x80", b"X\x04\x00\x00\x00\xf0\x80\x80\x80."),
        ("BINUNICODE of 0xf4 0x90", b"X\x04\x00\x00\x00\xf4\x90\x80\x80."),
        ("BINUNICODE of 0xe0 0x80", b"X\x03\x00\x00\x00\xe0\x80\x80."),
        ("BINUNICODE8 of four characters", b"\x8d" + size(10) + "aé€😀".encode() + b"."),
        ("PROTO twice", b"\x80\x03\x80\x04N."),
        ("PROTO 0", b"\x80\x00N."),
        ("PROTO that is cut", b"\x80"),
        ("STOP and more behind it", b"N.junk"),
        ("TUPLE1 on an empty stack", b"\x85."),
        ("TUPLE2 of one object", b"N\x86."),
        ("TUPLE3 over a mark", b"N(N\x87."),
        ("TUPLE3 above a mark", b"N(NNN\x87."),
        ("MEMOIZE on an empty stack", b"\x94."),
        ("BINPUT on an empty stack", b"q\x00."),
        ("BINPUT on a mark", b"(q\x00."),
        ("LONG_BINPUT on a mark", b"N(r\x00\x00\x00\x00."),
        ("MEMOIZE on a mark", b"N(\x94."),
        ("BINFLOAT that is cut", b"G\x00\x00"),
        ("BININT that is cut", b"J\x00"),
        ("STOP with two objects", b"NN."),
        ("STOP above a mark", b"(N."),
        ("REDUCE over a mark", b"N()R."),
        ("BUILD over a mark", b"N(}b."),
        ("APPEND over a mark", b"](Na."),
        ("SETITEM over a mark", b"}(NNs."),
    ]
    opcodes = Case(
        "scipy/gridinterpolator/load_grid_interpolator_opcodes",
        load_grid_interpolator,
        "load_grid_interpolator on data put together by hand: what Python's unpickler makes "
        "of each opcode before the reference rejects the object. STACK_GLOBAL of objects "
        "that are no strings, FRAME and the 8-byte lengths up to and beyond the largest "
        "size (OverflowError), frames that end inside an argument or a name, sets and "
        "frozensets with objects that cannot be hashed, APPEND, SETITEM and ADDITEMS on "
        "objects without these methods, containers that hold themselves, 20000 nested "
        "lists, REDUCE, NEWOBJ and NEWOBJ_EX of objects that are no callable or no class, "
        "persistent ids, extension codes, out-of-band buffers, POP, POP_MARK and DUP, "
        "names and strings that are not UTF-8, and every opcode on a stack that is too "
        "short or ends at a mark.",
    )
    for label, pickled in pickles:
        opcodes.call(label, pickled)
    return [opcodes]


def _kind_cases() -> list[Case]:
    """Return the cases of states whose items have other types than scipy writes."""
    empty = np.zeros(0)
    stand_in_state = b"\x80\x04" + _INSTANCE
    items: list[tuple[str, dict[str, Optional[bytes]]]] = [
        ("bounds_error an array [0.0]", {"bounds_error": _array(np.array([0.0]))}),
        ("bounds_error an array [1.0]", {"bounds_error": _array(np.array([1.0]))}),
        ("bounds_error an array [NaN]", {"bounds_error": _array(np.array([np.nan]))}),
        ("bounds_error an array [-0.0]", {"bounds_error": _array(np.array([-0.0]))}),
        ("bounds_error an array 0.0 without dimension", {"bounds_error": _array(np.array(0.0))}),
        ("bounds_error an array 2.0 without dimension", {"bounds_error": _array(np.array(2.0))}),
        ("bounds_error an array without elements", {"bounds_error": _array(empty)}),
        ("bounds_error an array of shape (0, 3)", {"bounds_error": _array(np.zeros((0, 3)))}),
        ("bounds_error an array of two zeros", {"bounds_error": _array(np.zeros(2))}),
        ("bounds_error an array [[0.0]]", {"bounds_error": _array(np.zeros((1, 1)))}),
        ("bounds_error an array [[1.0]]", {"bounds_error": _array(np.ones((1, 1)))}),
        ("bounds_error an array [False]", {"bounds_error": _array(np.array([False]))}),
        ("bounds_error an array [0] of int32", {"bounds_error": _array(np.array([0], dtype="i4"))}),
        (
            "bounds_error an array [256] of big-endian uint16",
            {"bounds_error": _array(np.array([256], dtype=">u2"))},
        ),
        ("bounds_error an array [0j]", {"bounds_error": _array(np.array([0j]))}),
        ("bounds_error an array [1j]", {"bounds_error": _array(np.array([1j]))}),
        (
            "bounds_error an array of the smallest float16",
            {"bounds_error": _array(np.array([1], dtype="u2").view("f2"))},
        ),
        (
            "bounds_error an array of a tiny long double",
            {"bounds_error": _array(np.array(["1e-4000"], dtype="f16"))},
        ),
        ("bounds_error a dtype", {"bounds_error": _dtype()}),
        ("bounds_error the stand-in class", {"bounds_error": _STAND_IN}),
        ("bounds_error an instance", {"bounds_error": _INSTANCE}),
        ("bounds_error asarray", {"bounds_error": _ASARRAY}),
        ("bounds_error NaN", {"bounds_error": _plain(float("nan"))}),
        ("bounds_error -0.0", {"bounds_error": _plain(-0.0)}),
        ("bounds_error an empty set", {"bounds_error": b"\x8f"}),
        ("bounds_error a set", {"bounds_error": b"\x8f(K\x01\x90"}),
        ("bounds_error an empty frozenset", {"bounds_error": b"(\x91"}),
        ("bounds_error an empty bytearray", {"bounds_error": b"\x96" + bytes(8)}),
        (
            "bounds_error a bytearray",
            {"bounds_error": b"\x96" + (1).to_bytes(8, "little") + b"\x00"},
        ),
        ("bounds_error 2**70", {"bounds_error": _plain(2**70)}),
        ("bounds_error -2**70", {"bounds_error": _plain(-(2**70))}),
        ("bounds_error ''", {"bounds_error": _plain("")}),
        ("bounds_error b''", {"bounds_error": _plain(b"")}),
        ("bounds_error b'\\x00'", {"bounds_error": _plain(b"\x00")}),
        ("bounds_error ()", {"bounds_error": _plain(())}),
        ("bounds_error []", {"bounds_error": _plain([])}),
        ("bounds_error {}", {"bounds_error": _plain({})}),
        ("bounds_error [0]", {"bounds_error": _plain([0])}),
        ("bounds_error {0: 0}", {"bounds_error": _plain({0: 0})}),
        ("bounds_error None", {"bounds_error": _plain(None)}),
        ("method 2**70", {"method": _plain(2**70)}),
        ("method -2**100", {"method": _plain(-(2**100))}),
        ("method -5", {"method": _plain(-5)}),
        ("method with a newline", {"method": _plain("lin\near")}),
        ("method ''", {"method": _plain("")}),
        ("method 'Linear'", {"method": _plain("Linear")}),
        ("method with other characters", {"method": _plain("linéar €😀")}),
        ("method and bounds_error", {"method": _plain("cubic"), "bounds_error": _plain(True)}),
        ("method and no grid", {"method": _plain("cubic"), "_grid": None}),
        ("bounds_error and no grid", {"bounds_error": _plain(True), "_grid": None}),
        ("no grid and no values", {"_grid": None, "_values": None}),
        ("a grid that is an array without dimension", {"_grid": _array(np.array(1.0))}),
        ("a grid that is an instance", {"_grid": _INSTANCE}),
        ("a grid that is asarray", {"_grid": _ASARRAY}),
        ("a grid that is _reconstruct", {"_grid": _RECONSTRUCT}),
        ("a grid that is the stand-in class", {"_grid": _STAND_IN}),
        ("a grid that is the class numpy.ndarray", {"_grid": _NDARRAY}),
        ("a grid that is a dtype", {"_grid": _dtype()}),
        ("a grid that is 2**70", {"_grid": _plain(2**70)}),
        ("a grid that is a string of three characters", {"_grid": _plain("abc")}),
        ("a grid that is bytes of one byte", {"_grid": _plain(b"a")}),
        ("a grid that is an empty dict", {"_grid": _plain({})}),
        ("a grid that is an empty frozenset", {"_grid": b"(\x91"}),
        ("a grid that is an empty bytearray", {"_grid": b"\x96" + bytes(8)}),
        ("a grid that is an array of two numbers", {"_grid": _array(np.array([1.0, 2.0]))}),
        ("a grid that is an array of three numbers", {"_grid": _array(np.array([1.0, 2.0, 3.0]))}),
        ("a grid that is an array of shape (2, 3, 1)", {"_grid": _array(np.zeros((2, 3, 1)))}),
        ("a grid that is an array of shape (2, 0)", {"_grid": _array(np.zeros((2, 0)))}),
        ("a grid that is an array of shape (0, 2)", {"_grid": _array(np.zeros((0, 2)))}),
        ("a grid that is an array of shape (3, 0)", {"_grid": _array(np.zeros((3, 0)))}),
        ("a grid that is an array of shape (2, 1)", {"_grid": _array(np.zeros((2, 1)))}),
        (
            "a grid that is a column-major array",
            {
                "_grid": _array(
                    np.asfortranarray(np.array([[0.0, 1.0, 3.0, 4.0], [0.0, 2.0, 5.0, 6.0]])),
                    order=_plain(True),
                    data=_plain(
                        np.array([[0.0, 1.0, 3.0, 4.0], [0.0, 2.0, 5.0, 6.0]]).tobytes("F")
                    ),
                ),
                "_values": _array(np.arange(16.0).reshape(4, 4)),
            },
        ),
        ("a grid of nested lists", {"_grid": _plain([[0.0, 1.0, 3.0], [0.0, 2.0, 5.0, 6.0]])}),
        ("a grid of two numbers", {"_grid": _plain([1.0, 2.0])}),
        ("a grid of None and None", {"_grid": _plain([None, None])}),
        ("an axis with booleans", {"_grid": _plain(([False, True, 3], [0.0, 2.0, 5.0, 6.0]))}),
        ("an axis with 2**70", {"_grid": _plain(([0, 1, 2**70], [0.0, 2.0, 5.0, 6.0]))}),
        (
            "an axis with 2**70 + 2**17 + 1",
            {"_grid": _plain(([0, 1, 2**70 + 2**17 + 1], (0, 2, 5, 6)))},
        ),
        ("an axis with 2**70 + 2**17", {"_grid": _plain(([0, 1, 2**70 + 2**17], (0, 2, 5, 6)))}),
        (
            "an axis with 2**70 + 3 * 2**17",
            {"_grid": _plain(([0, 1, 2**70 + 3 * 2**17], (0, 2, 5, 6)))},
        ),
        ("an axis with -2**200 + 1", {"_grid": _plain(([-(2**200) + 1, 1, 2], (0, 2, 5, 6)))}),
        (
            "an axis with 2**1024 - 2**970",
            {"_grid": _plain(([0, 1, 2**1024 - 2**970], (0, 2, 5, 6)))},
        ),
        (
            "an axis with 2**1024 - 2**970 - 1",
            {"_grid": _plain(([0, 1, 2**1024 - 2**970 - 1], (0, 2, 5, 6)))},
        ),
        ("an axis with 2**1024", {"_grid": _plain(([0, 1, 2**1024], [0.0, 2.0, 5.0, 6.0]))}),
        ("an axis with -2**1024", {"_grid": _plain(([-(2**1024), 1, 2], [0.0, 2.0, 5.0, 6.0]))}),
        ("an axis with None", {"_grid": _plain(([0, 1, None], [0.0, 2.0, 5.0, 6.0]))}),
        ("an axis without points", {"_grid": _plain(([], [0.0, 2.0, 5.0, 6.0]))}),
        ("an axis that is a number", {"_grid": _plain((1.0, [0.0, 2.0, 5.0, 6.0]))}),
        ("an axis that is None", {"_grid": _plain((None, [0.0, 2.0, 5.0, 6.0]))}),
        ("an axis with -2**63", {"_grid": _plain(([-(2**63), 1, 2], [0.0, 2.0, 5.0, 6.0]))}),
        ("an axis with 2**64 - 1", {"_grid": _plain(([0, 1, 2**64 - 1], [0.0, 2.0, 5.0, 6.0]))}),
        ("an axis with 2**64", {"_grid": _plain(([0, 1, 2**64], [0.0, 2.0, 5.0, 6.0]))}),
        ("an axis with 2**53 + 1", {"_grid": _plain(([0, 1, 2**53 + 1], [0.0, 2.0, 5.0, 6.0]))}),
        ("values of nested lists", {"_values": _plain(_TABLE.tolist())}),
        ("values of nested tuples", {"_values": _plain(tuple(map(tuple, _TABLE.tolist())))}),
        (
            "values of nested lists of integers and booleans",
            {"_values": _plain([[1, True, 2**70, None]] * 3)},
        ),
        ("values a list", {"_values": _plain([1.0] * 12)}),
        ("values None", {"_values": _plain(None)}),
        ("values a number", {"_values": _plain(1.5)}),
        ("values an empty list", {"_values": _plain([])}),
        ("values of two empty lists", {"_values": _plain([[], []])}),
        ("values of nested lists of another shape", {"_values": _plain([[1.0, 2.0], [3.0, 4.0]])}),
        ("values of nested lists with 2**1024", {"_values": _plain([[1, 2, 3, 2**1024]] * 3)}),
    ]
    kinds = Case(
        "scipy/gridinterpolator/load_grid_interpolator_kinds",
        load_grid_interpolator,
        "load_grid_interpolator on pickles put together by hand (protocol 3) whose state "
        "holds other objects than scipy writes: bounds_error as an array (the truth of "
        "its one element; ValueError for none or several) and as every other object, a "
        "method that is a long integer or has other characters, the order of the checks "
        "of method, bounds_error, grid and values, a grid without a length and of other "
        "types, a matrix as the grid whose rows have no points, axes and values as lists "
        "with integers of any size (OverflowError from 2**1024), booleans and None, and "
        "states that are no dict.",
    )
    for label, changed in items:
        kinds.call(label, _interpolator(**changed))
    for label, state in (
        ("a list", _plain([1])),
        ("an integer", _plain(5)),
        ("a string", _plain("abc")),
        ("bytes", _plain(b"x")),
        ("a float", _plain(1.5)),
        ("True", _plain(True)),
        ("a set", b"\x8f"),
        ("a frozenset", b"(\x91"),
        ("a bytearray", b"\x96" + bytes(8)),
        ("an array", _array(_TABLE)),
        ("a dtype", _dtype()),
        ("a big-endian int16 dtype", _dtype("i2", (3, ">", *_DTYPE_STATE[2:]))),
        ("a long double dtype", _dtype("f16")),
        ("a complex dtype", _dtype("c8")),
        ("a bool dtype", _dtype("b1", (3, "|", *_DTYPE_STATE[2:]))),
        ("the stand-in class", _STAND_IN),
        ("the class numpy.ndarray", _NDARRAY),
        ("the class numpy.dtype", _DTYPE),
        ("an instance", _INSTANCE),
        ("asarray", _ASARRAY),
        ("_reconstruct", _RECONSTRUCT),
        ("2**70", _plain(2**70)),
    ):
        kinds.call(f"a state that is {label}", stand_in_state + state + b"b.")
    kinds.call(
        "a state whose keys are bytes",
        stand_in_state + b"}(" + _plain(b"method") + _plain("linear") + b"ub.",
    )
    kinds.call(
        "a state with a key twice",
        _interpolator()[:-2] + _plain("method") + _plain("nearest") + b"sb.",
    )
    return [kinds]


def _loader_cases() -> list[Case]:
    """Return the cases of ``load_grid_interpolator`` on other pickles than the table."""
    rng = _rng(9)
    grid = (np.array([0.0, 1.0, 3.0]), np.array([0.0, 2.0, 5.0, 6.0]))
    values = rng.standard_normal((3, 4))
    pickles = Case(
        "scipy/gridinterpolator/load_grid_interpolator_pickles",
        load_grid_interpolator,
        "load_grid_interpolator on pickles of scipy interpolators made here: every pickle "
        "protocol (3 and 4 load; 0 to 2 and 5 name objects the reference rejects), fill "
        "values of every kind (integers of one, two, four and eight bytes in the pickle), "
        "descending axes, an axis of 300 points, and axes and values as scipy does not store "
        "them but the reference converts (float32, integers of every size, big-endian, "
        "column-major order, lists, a matrix as the grid, the order of an array as the "
        f"integers 0 and 1). Standard normal numbers of default_rng([{SEED}, 9]).",
    )
    for protocol in range(pickle.HIGHEST_PROTOCOL + 1):
        pickles.call(f"protocol {protocol}", _pickled_interpolator(protocol))
    pickles.call("protocol 3, no fill value", _pickled_interpolator(3, fill_value=None))
    for label, changes in (
        ("fill value None", {"fill_value": None}),
        ("fill value missing", {"fill_value": ...}),
        ("fill value NaN", {"fill_value": float("nan")}),
        ("fill value int", {"fill_value": 3}),
        ("fill value True", {"fill_value": True}),
        ("fill value -0.0", {"fill_value": -0.0}),
        ("bounds_error missing", {"bounds_error": ...}),
        ("bounds_error 0", {"bounds_error": 0}),
        ("bounds_error 0.0", {"bounds_error": 0.0}),
        ("fill value 300 (two bytes)", {"fill_value": 300}),
        ("fill value 70000 (four bytes)", {"fill_value": 70000}),
        ("fill value -3", {"fill_value": -3}),
        ("fill value 2**40 (a long integer)", {"fill_value": 2**40}),
        ("fill value -2**40 - 1 (a long integer)", {"fill_value": -(2**40) - 1}),
        ("fill value 2**63 - 1", {"fill_value": 2**63 - 1}),
        ("grid as a list", {"_grid": list(grid)}),
        ("axes as a list and a tuple", {"_grid": ([0.0, 1.0, 3.0], (0, 2, 5, 6))}),
        ("integer axes", {"_grid": (grid[0].astype(np.int32), grid[1].astype(np.uint8))}),
        (
            "a matrix as the grid",
            {
                "_grid": np.array([[0.0, 1.0, 2.0, 3.5], [2.0, 3.0, 4.0, 9.0]]),
                "_values": rng.standard_normal((4, 4)),
            },
        ),
        ("float32 values", {"_values": values.astype(np.float32)}),
        ("int64 values", {"_values": (values * 10.0).astype(np.int64)}),
        ("int16 values", {"_values": (values * 100.0).astype(np.int16)}),
        ("int8 values", {"_values": (values * 50.0).astype(np.int8)}),
        ("uint16 values", {"_values": (np.abs(values) * 20000.0).astype(np.uint16)}),
        ("uint32 values", {"_values": (np.abs(values) * 1e9).astype(np.uint32)}),
        ("uint64 values", {"_values": (np.abs(values) * 6e18).astype(np.uint64)}),
        ("bool values", {"_values": values > 0.0}),
        ("big-endian values", {"_values": values.astype(">f8")}),
        ("column-major values", {"_values": np.asfortranarray(values)}),
        ("reversed values (a view)", {"_values": values[::-1]}),
    ):
        pickles.call(label, _pickled_interpolator(**changes))
    descending = RegularGridInterpolator(
        (grid[0][::-1].copy(), grid[1][::-1].copy()),
        values,
        method="linear",
        bounds_error=False,
        fill_value=None,
    )
    pickles.call("descending axes", pickle.dumps(descending, protocol=4))
    # An axis of 300 points: its length takes two bytes in the pickle.
    long_axis = np.cumsum(rng.uniform(0.1, 1.0, 300))
    pickles.call(
        "an axis of 300 points",
        _pickled_interpolator(_grid=(long_axis, grid[1]), _values=rng.standard_normal((300, 4))),
    )
    # numpy reads the order of an array state as a C int: 0 and 1 for False and True.
    pickles.call("booleans as the integer 0", _integer_booleans(_pickled_interpolator(3)))
    pickles.call("lengths and memo indices of full width", _wide(_pickled_interpolator(3)))
    pickles.call(
        "booleans as the integers 0 and 1",
        _integer_booleans(_pickled_interpolator(3, _values=np.asfortranarray(values))),
    )

    rejected = Case(
        "scipy/gridinterpolator/load_grid_interpolator_rejected",
        load_grid_interpolator,
        "The exceptions of load_grid_interpolator: pickles of other objects (as "
        "tests/test_gridinterpolator.py tries them) and of names next to the allowed ones, "
        "interpolators with another method or "
        "with bounds_error, states without grid or values or with a grid or values the "
        "constructor rejects, objects without a state or with one that is no dict, and data "
        "that is cut off or no pickle. Also pickles with one opcode changed and a few "
        "tables that load after SETITEM changed a list or whose axes are Latin-1 strings.",
    )
    table = TABLE.read_bytes()
    stand_in = b"\x80\x04\x8c\x16scipy.interpolate._rgi\x8c\x17RegularGridInterpolator\x93)\x81"
    protocol_3 = _pickled_interpolator(3)
    # The shape (3, 4) of the values as (3, 5): numpy rejects the buffer of 12 numbers.
    if protocol_3.count(b"K\x03K\x04\x86") != 1:
        raise RuntimeError("the pickle of protocol 3 holds the shape of the values otherwise")
    wrong_size = protocol_3.replace(b"K\x03K\x04\x86", b"K\x03K\x05\x86")
    for label, pickled in (
        ("os.system", pickle.dumps(os.system)),
        ("a dict", pickle.dumps({"a": 1})),
        ("a list", pickle.dumps([1, 2.5, "x", None, True])),
        ("None", pickle.dumps(None)),
        ("a float", pickle.dumps(3.5)),
        ("a numpy array", pickle.dumps(np.zeros(3), protocol=4)),
        ("method nearest", _pickled_interpolator(method="nearest")),
        ("method None", _pickled_interpolator(method=None)),
        ("method missing", _pickled_interpolator(method=...)),
        ("method 3", _pickled_interpolator(method=3)),
        ("method True", _pickled_interpolator(method=True)),
        ("bounds_error True", _pickled_interpolator(bounds_error=True)),
        ("bounds_error 1", _pickled_interpolator(bounds_error=1)),
        ("bounds_error a string", _pickled_interpolator(bounds_error="no")),
        ("bounds_error 2.5", _pickled_interpolator(bounds_error=2.5)),
        ("grid True", _pickled_interpolator(_grid=True)),
        ("grid 1.5", _pickled_interpolator(_grid=1.5)),
        ("an axis of no points", _pickled_interpolator(_grid=(np.zeros(0), grid[1]))),
        (
            "a matrix of one column as the grid",
            _pickled_interpolator(_grid=np.array([[0.0], [1.0]])),
        ),
        ("values of no rows", _pickled_interpolator(_values=np.zeros((0, 4)))),
        (
            "a matrix without columns as the grid",
            _pickled_interpolator(_grid=np.zeros((2, 0))),
        ),
        (
            "a matrix without columns as the grid, protocol 3",
            _pickled_interpolator(3, _grid=np.zeros((2, 0))),
        ),
        ("a matrix without rows as the grid", _pickled_interpolator(_grid=np.zeros((0, 2)))),
        ("a matrix of three rows as the grid", _pickled_interpolator(_grid=np.zeros((3, 0)))),
        ("another class of scipy.interpolate", pickle.dumps(NearestNDInterpolator)),
        ("a function of scipy that is not asarray", pickle.dumps(scipy.linalg.expm)),
        (
            "RegularGridInterpolator of another module",
            b"\x80\x04\x8c\x02os\x8c\x17RegularGridInterpolator\x93.",
        ),
        ("asarray of numpy", b"\x80\x04\x8c\x05numpy\x8c\x07asarray\x93."),
        ("an array with a buffer of another size", wrong_size),
        ("no grid", _pickled_interpolator(_grid=...)),
        ("no values", _pickled_interpolator(_values=...)),
        ("one axis", _pickled_interpolator(_grid=(grid[0],))),
        ("three axes", _pickled_interpolator(_grid=(grid[0], grid[1], grid[0]))),
        ("grid None", _pickled_interpolator(_grid=None)),
        ("grid 5", _pickled_interpolator(_grid=5)),
        ("descending axis", _pickled_interpolator(_grid=(grid[0][::-1].copy(), grid[1]))),
        ("an axis of one point", _pickled_interpolator(_grid=(np.array([1.0]), grid[1]))),
        ("values of another shape", _pickled_interpolator(_values=values[:2])),
        ("values of one dimension", _pickled_interpolator(_values=values[0])),
        ("no state", stand_in + b"."),
        ("state a tuple", stand_in + b"K\x01\x85b."),
        ("state None", stand_in + b"Nb."),
        ("state an empty dict", stand_in + b"}b."),
        ("no data", b""),
        ("only the protocol opcode", table[:1]),
        ("only the protocol", table[:2]),
        ("cut in the frame length", table[:5]),
        ("cut after the frame length", table[:11]),
        ("cut in the frame", table[:30000]),
        ("without the last byte", table[:-1]),
        ("protocol 3 cut in a name", protocol_3[:3]),
        ("protocol 3 without STOP", protocol_3[:-1]),
        ("protocol 6", b"\x80\x06."),
        ("no opcode", b"\xff"),
        ("a quote", b"'"),
        ("a backslash", b"\\"),
        ("a printable byte that is no opcode", b"z"),
        ("STOP on an empty stack", b"."),
        ("STOP on a mark", b"(."),
        ("TUPLE without a mark", b"t"),
        ("a memo that is not there", b"h\x05."),
        # MEMOIZE takes the number of memoized objects as its index, here 2 and not 6.
        (
            "MEMOIZE after an index further on",
            b"\x80\x04K\x05\x94K\x07r\x05\x00\x00\x00K\x09\x94h\x06.",
        ),
    ):
        rejected.call(label, pickled)
    _damaged_cases(rejected)
    return [pickles, rejected]


def _damaged_cases(rejected: Case) -> None:
    """Add to ``rejected`` the pickles of a small table with one opcode changed.

    The table is the unit square of ``[[0.25, -0.0], [1.0, 2.0]]`` that scipy pickles at
    protocol 3. Each ``BINPUT`` turned into ``SETITEM`` (but the two that set an item of an
    array): some set an item of a string whose key is an array, and Python converts the
    key to an index first and raises its ``TypeError``. The ``NEWTRUE`` at byte 307 turned
    into ``SETITEM`` sets an item of the class ``numpy.dtype``. The dict of the state turned
    into a list gets ``SETITEMS`` with a string as the key. Further: a method that is an
    integer of more than 128 bits and one of more decimal digits than Python converts to a
    string, grids of bytes, whose items are numbers, lists changed by ``SETITEM`` in tables
    that load, two axes whose data are Latin-1 strings of one length, and item assignments
    on objects of each kind with keys of each kind.
    """
    square = pickle.dumps(
        RegularGridInterpolator(
            (np.arange(2.0), np.arange(2.0)),
            np.array([[0.25, -0.0], [1.0, 2.0]]),
            bounds_error=False,
            fill_value=0.0,
        ),
        protocol=3,
    )
    if len(square) != 567:
        raise RuntimeError("scipy pickles the unit square otherwise: check the positions")
    # At these two the item of an array is set, which the port does not read.
    array_targets = (381, 418)
    puts = [
        position
        for opcode, _, position in pickletools.genops(square)
        if opcode.name == "BINPUT" and position is not None and position not in array_targets
    ]
    for position in puts:
        changed = square[:position] + b"s" + square[position + 1 :]
        rejected.call(f"BINPUT at byte {position} turned into SETITEM", changed)
    empty_dict = square.index(b"}", square.index(b"\x81"))
    rejected.call(
        "the dict of the state turned into a list",
        square[:empty_dict] + b"]" + square[empty_dict + 1 :],
    )
    for label, method in (
        ("2**128", 2**128),
        ("-2**128 - 1", -(2**128) - 1),
        ("10**4299, of 4300 digits", 10**4299),
        ("-10**4300 + 1, of 4300 digits", -(10**4300) + 1),
        ("10**4300, of 4301 digits", 10**4300),
        ("2**20000", 2**20000),
    ):
        rejected.call(f"method {label}", _pickled_interpolator(method=method))
    rejected.call("a grid of bytes", _pickled_interpolator(_grid=b"01"))
    rejected.call("a grid of a bytearray", _pickled_interpolator(_grid=bytearray(b"01")))
    rejected.call(
        "a grid of BYTEARRAY8", _interpolator(_grid=b"\x96" + (2).to_bytes(8, "little") + b"01")
    )
    if square[307] != 0x88:
        raise RuntimeError("the unit square has no NEWTRUE at byte 307")
    rejected.call(
        "NEWTRUE at byte 307 turned into SETITEM on the class numpy.dtype",
        square[:307] + b"s" + square[308:],
    )
    rejected.call("a list item set by the class numpy.dtype", b"]" + _DTYPE + b"K\x01s.")
    # A list changed by SETITEM in a table that loads: the fill value and a row.
    rejected.call(
        "a fill value set by a negative index",
        _interpolator(fill_value=_plain([1.5]) + _plain(-1) + _plain(3.5) + b"s"),
    )
    rejected.call(
        "a row of the values set by index",
        _interpolator(
            _values=_plain([[0.0, 1.0, 2.0, 3.0], [4.0, 5.0, 6.0, 7.0], [8.0, 9.0, 10.0, 11.0]])
            + _plain(1)
            + _plain([-4.0, -5.0, -6.0, -7.0])
            + b"s"
        ),
    )
    # Two axes from two strings of the same length: each array has its own encoding.
    first, second = np.array([0.0, 1.0, 3.0]), np.array([0.0, 2.0, 5.0])
    rejected.call(
        "two axes of Latin-1 strings of one length",
        _interpolator(
            _grid=_tuple(
                _array(first, data=_plain(first.tobytes().decode("latin1"))),
                _array(second, data=_plain(second.tobytes().decode("latin1"))),
            ),
            _values=_array(np.arange(9.0).reshape(3, 3)),
        ),
    )
    # SETITEM on a list with an integer key changes the item.
    for label, setitems in (
        ("a list item set by index", _plain(0) + _plain("x")),
        ("a list item set by a negative index", _plain(-1) + _plain("x")),
        ("a list item set by True", _plain(True) + _plain("x")),
        ("a list item set beyond its end", _plain(2) + _plain("x")),
        ("a list item set before its start", _plain(-3) + _plain("x")),
        ("a list item set by 2**70", _plain(2**70) + _plain("x")),
        ("a list item set by a float", _plain(1.5) + _plain("x")),
        ("a list item set by None", _plain(None) + _plain("x")),
        ("a list item set by an array", _array(np.zeros(1)) + _plain("x")),
        ("a list item set by an integer array", _array(np.array(1)) + _plain("x")),
        ("a list item set by a big-endian array", _array(np.array(-2, dtype=">i2")) + _plain("x")),
        (
            "a list item set by an array of 2**64 - 1",
            _array(np.array(2**64 - 1, dtype="u8")) + _plain("x"),
        ),
        ("a list item set by a bool array", _array(np.array(True)) + _plain("x")),
    ):
        rejected.call(label, b"\x80\x03" + _plain(["a", "b"]) + b"(" + setitems + b"u.")
    for label, target in (
        ("a string", _plain("ab")),
        ("a tuple", _plain((1, 2))),
        ("a set", b"\x8f(K\x01\x90"),
        ("a frozenset", b"(K\x01\x91"),
        ("bytes", _plain(b"ab")),
        ("a dtype", _dtype()),
        ("the class numpy.dtype", _DTYPE),
        ("None", _plain(None)),
    ):
        for key_label, key in (
            ("2**70", _plain(2**70)),
            ("an array", _array(np.zeros(1))),
            ("an integer array", _array(np.array(1))),
            ("an integer", _plain(0)),
        ):
            rejected.call(
                f"an item of {label} set by {key_label}",
                b"\x80\x03" + target + key + _plain(1) + b"s.",
            )


def record() -> list[Case]:
    """Record the cases of the scipy functions.

    Raises:
        RuntimeError: If another scipy than the one of the reference is installed.
    """
    if scipy.__version__ != SCIPY_VERSION:
        raise RuntimeError(
            f"scipy {scipy.__version__} is installed, the cases need {SCIPY_VERSION}"
        )
    return [
        *_openblas_cases(),
        *_svd_kernel_cases(),
        *_svd_cases(),
        *_least_squares_cases(),
        *_reference_cases(),
        *_dense_cases(),
        *_backward_error_cases(),
        *_branch_cases(),
        *_pivot_threshold_and_thread_cases(),
        *_table_cases(),
        *_scipy_interpolator_cases(),
        *_reference_interpolator_cases(),
        *_loader_cases(),
        *_dtype_cases(),
        *_fill_cases(),
        *_state_cases(),
        *_opcode_cases(),
        *_kind_cases(),
    ]
