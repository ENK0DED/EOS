"""Golden cases of the Holt-Winters fallback of the price predictions.

``PricePredictionProviderBase._predict_ets`` (``prediction/priceabc.py``) clips the price
history and extends it with statsmodels' ``ExponentialSmoothing(seasonal="add")``, fitted
with scipy's L-BFGS-B on a finite-difference gradient. The Rust crate ``eos-holtwinters``
ports that whole path, so the cases follow it from the bottom up:

- ``openblas/*``: the BLAS and LAPACK routines the path reaches, called through scipy
  (``scipy.libs``, OpenBLAS 0.3.30) and numpy (``numpy.libs``, OpenBLAS 0.3.31.188). Their
  results depend on the order in which the kernels of the processor sum (Haswell kernels
  here: AVX2 and FMA), so they are recorded for many lengths.
- ``pandas/*``: the rolling mean statsmodels takes the trend of the history with.
- ``initialization/*``, ``smoother/*``, ``brute/*``: the parts of statsmodels.
- ``scipy/*``: the finite-difference gradient and the L-BFGS-B minimizer on small test
  functions that only add, subtract, multiply and divide (the Rust test repeats them), with
  bounds that become active.
- ``priceabc/*``: the functions of the reference, and ``fit_trace``: the steps of
  ``_predict_ets`` with what each one produced (start parameters, objective at the start
  and at each iteration, fitted parameters, forecast), so that a difference can be located.

The functions of the reference are methods that only use ``_cap_outliers`` of ``self``;
they are called on ``_Provider``, a plain class that borrows them.
"""

import contextlib
import io
import json
import math
from typing import Any, Callable, Optional, cast

import numpy as np
import pandas as pd
import scipy.optimize
import statsmodels
from scipy.linalg import blas, lapack
from scipy.optimize import _lbfgsb
from scipy.optimize._numdiff import approx_derivative
from statsmodels.tsa.exponential_smoothing import initialization as sm_initialization
from statsmodels.tsa.holtwinters import _exponential_smoothers as sm_smoothers
from statsmodels.tsa.holtwinters import model as sm_model

from akkudoktoreos.prediction.priceabc import PricePredictionProviderBase
from parity import reference
from parity.case import Case

SEED = 20261218

# Libraries of the reference that ``parity/reference.py`` does not pin.
LIBRARIES = {"statsmodels": "0.15.0", "pandas": "3.1.2"}


class _Provider:
    """Stand-in for a price provider: borrows the forecasting helpers of the base class."""

    _cap_outliers = PricePredictionProviderBase._cap_outliers
    _predict_ets = PricePredictionProviderBase._predict_ets


# The borrowed methods are typed for the base class: tell the type checker it is one.
_PROVIDER = cast("PricePredictionProviderBase[Any]", _Provider())


def _check_libraries() -> None:
    """Refuse to record from other versions of statsmodels and pandas."""
    installed = {"statsmodels": statsmodels.__version__, "pandas": pd.__version__}
    if installed != LIBRARIES:
        raise RuntimeError(f"the reference uses {LIBRARIES}, installed are {installed}")


# --- wrappers: BLAS and LAPACK -------------------------------------------------------


def _segments(values: np.ndarray, lengths: np.ndarray) -> list[np.ndarray]:
    """Split ``values`` into consecutive pieces of the given lengths (copies)."""
    ends = np.cumsum(lengths)
    return [values[end - length : end].copy() for end, length in zip(ends, lengths, strict=True)]


def ddot(x: np.ndarray, y: np.ndarray, lengths: np.ndarray) -> np.ndarray:
    """Return ``scipy.linalg.blas.ddot`` of each pair of pieces of ``x`` and ``y``."""
    pairs = zip(_segments(x, lengths), _segments(y, lengths), strict=True)
    return np.array([blas.ddot(left, right) for left, right in pairs])


def numpy_dot(x: np.ndarray, y: np.ndarray, lengths: np.ndarray) -> np.ndarray:
    """Return ``left.T @ right`` of each pair of pieces of ``x`` and ``y``."""
    pairs = zip(_segments(x, lengths), _segments(y, lengths), strict=True)
    return np.array([left.T @ right for left, right in pairs])


def daxpy(a: np.ndarray, x: np.ndarray, y: np.ndarray, lengths: np.ndarray) -> np.ndarray:
    """Return ``y + a * x`` by ``scipy.linalg.blas.daxpy`` for each pair of pieces."""
    pairs = zip(a, _segments(x, lengths), _segments(y, lengths), strict=True)
    return np.concatenate(
        [blas.daxpy(left, right, a=float(factor)) for factor, left, right in pairs]
    )


def dnrm2(x: np.ndarray, lengths: np.ndarray) -> np.ndarray:
    """Return ``scipy.linalg.blas.dnrm2`` of each piece of ``x``."""
    return np.array([blas.dnrm2(piece) for piece in _segments(x, lengths)])


def dscal(a: np.ndarray, x: np.ndarray, lengths: np.ndarray) -> np.ndarray:
    """Return ``a * x`` by ``scipy.linalg.blas.dscal`` for each piece of ``x``."""
    pairs = zip(a, _segments(x, lengths), strict=True)
    return np.concatenate([blas.dscal(float(factor), piece) for factor, piece in pairs])


def dgemv(
    a: np.ndarray, x: np.ndarray, y: np.ndarray, shapes: np.ndarray, alphas: np.ndarray, incy: int
) -> np.ndarray:
    """Return ``y + alpha * A^T x`` by ``scipy.linalg.blas.dgemv`` (``trans=1``, ``beta=1``).

    Matrix ``k`` has the shape ``shapes[k]`` (rows, columns) and its values are the next piece
    of ``a`` in column-major order; ``x`` and ``y`` hold the next ``rows`` and ``columns``
    values. With ``incy > 1``, ``y`` is handed over with that stride.
    """
    results = []
    a_end = x_end = y_end = 0
    for (rows, columns), alpha in zip(shapes.tolist(), alphas.tolist(), strict=True):
        matrix = np.asfortranarray(a[a_end : a_end + rows * columns].reshape(columns, rows).T)
        vector = x[x_end : x_end + rows]
        start = y[y_end : y_end + columns]
        a_end += rows * columns
        x_end += rows
        y_end += columns
        if incy == 1:
            results.append(blas.dgemv(alpha, matrix, vector, beta=1.0, y=start.copy(), trans=1))
        else:
            spread = np.zeros(incy * columns)
            spread[::incy] = start
            product = blas.dgemv(alpha, matrix, vector, beta=1.0, y=spread, incy=incy, trans=1)
            results.append(product[::incy])
    return np.concatenate(results)


def dpotrf(a: np.ndarray) -> list[Any]:
    """Return the matrix after ``dpotrf("U")`` (the lower triangle stays) and ``info``."""
    factor, info = lapack.dpotrf(a, lower=0, clean=0)
    return [factor, int(info)]


def dtrtrs(a: np.ndarray, b: np.ndarray, trans: int) -> list[Any]:
    """Return the solution of ``dtrtrs("U", "N" or "T", "N")`` and ``info``.

    A ``b`` of one dimension is one right hand side.
    """
    solution, info = lapack.dtrtrs(a, b, lower=0, trans=trans, unitdiag=0)
    return [solution, int(info)]


def trend_design_pinv() -> np.ndarray:
    """Return the pseudo-inverse ``_initialization_heuristic`` fits the level with."""
    exog = np.c_[np.ones(10), np.arange(10) + 1]
    return np.linalg.pinv(exog)


# --- wrappers: pandas and statsmodels ------------------------------------------------


def rolling_mean(values: np.ndarray, window: int, center: bool) -> np.ndarray:
    """Return ``pd.Series(values).rolling(window, center=center).mean()`` as an array.

    A copy: ``to_numpy`` of pandas 3 hands out a read-only view of the Series, a mark of
    this conversion; statsmodels keeps the Series and never writes to it.
    """
    return pd.Series(values).rolling(window, center=center).mean().to_numpy(copy=True)


def holt_win_add(
    x: np.ndarray,
    xi: np.ndarray,
    p: np.ndarray,
    bounds: np.ndarray,
    y: np.ndarray,
    m: int,
    transform: bool,
) -> list[Any]:
    """Return the errors of ``holt_win__add`` and their sum of squares (``err.T @ err``).

    The call writes ``x`` into the selected entries of ``p``.
    """
    hw_args = sm_smoothers.HoltWintersArgs(xi, p, bounds, y, m, len(y), transform)
    err = sm_smoothers.holt_win__add(x, hw_args)
    return [err, err.T @ err]


# --- wrappers: scipy -----------------------------------------------------------------


def _test_function(
    function: str, weights: np.ndarray, centers: np.ndarray, coupling: float
) -> Callable[[np.ndarray], float]:
    """Return a test function of Python floats, summed from left to right.

    - ``quadratic``: ``sum(w[i] * d[i] * d[i] + coupling * d[i] * d[i + 1])`` with
      ``d = x - centers``, the coupling term for all but the last ``i``.
    - ``rosenbrock``: ``sum(100 * t * t + u * u)`` with ``t = x[i + 1] - x[i] * x[i]`` and
      ``u = 1 - x[i]``; ``weights``, ``centers`` and ``coupling`` are not used.
    - ``nan``: ``quadratic`` plus NaN.
    - ``inf wall`` and ``nan wall``: ``quadratic`` plus infinity or NaN where ``x[0] > 1``,
      else plus 0.
    - ``constant``: 1.0 everywhere.
    """
    w = weights.tolist()
    c = centers.tolist()

    def quadratic(x: np.ndarray) -> float:
        values = x.tolist()
        total = 0.0
        for i in range(len(values)):
            d = values[i] - c[i]
            total += w[i] * d * d
            if i + 1 < len(values):
                total += coupling * d * (values[i + 1] - c[i + 1])
        return total

    def rosenbrock(x: np.ndarray) -> float:
        values = x.tolist()
        total = 0.0
        for i in range(len(values) - 1):
            t = values[i + 1] - values[i] * values[i]
            u = 1.0 - values[i]
            total += 100.0 * t * t + u * u
        return total

    def not_a_number(x: np.ndarray) -> float:
        return quadratic(x) + math.nan

    def infinite_wall(x: np.ndarray) -> float:
        return quadratic(x) + (math.inf if x.tolist()[0] > 1.0 else 0.0)

    def nan_wall(x: np.ndarray) -> float:
        return quadratic(x) + (math.nan if x.tolist()[0] > 1.0 else 0.0)

    def constant(x: np.ndarray) -> float:
        return 1.0

    return {
        "quadratic": quadratic,
        "rosenbrock": rosenbrock,
        "constant": constant,
        "nan": not_a_number,
        "inf wall": infinite_wall,
        "nan wall": nan_wall,
    }[function]


def gradient(
    function: str,
    x0: np.ndarray,
    lower: np.ndarray,
    upper: np.ndarray,
    weights: np.ndarray,
    centers: np.ndarray,
    coupling: float,
) -> np.ndarray:
    """Return the gradient L-BFGS-B gets: two points, absolute step 1e-8, within bounds."""
    fun = _test_function(function, weights, centers, coupling)
    return approx_derivative(
        fun, x0, method="2-point", abs_step=1e-8, f0=fun(x0), bounds=(lower, upper)
    )


def minimize_lbfgsb(
    function: str,
    x0: np.ndarray,
    lower: np.ndarray,
    upper: np.ndarray,
    weights: np.ndarray,
    centers: np.ndarray,
    coupling: float,
    maxfun: int,
    maxiter: int,
    options: Optional[dict[str, Any]] = None,
) -> dict[str, Any]:
    """Minimize a test function like statsmodels does: L-BFGS-B, bounds, no gradient.

    The bounds are the pairs ``(lower[i], upper[i])``; a lower bound of -inf and an upper
    bound of inf are passed as ``None``, every other value (NaN, the other infinity) as it
    is. Empty bounds are ``bounds=None``. ``options`` holds further options of the method
    besides ``maxfun`` and ``maxiter``. Returns the result, and the objective and the point
    the callback gets after each iteration.
    """
    fun = _test_function(function, weights, centers, coupling)
    objectives: list[float] = []
    iterates: list[np.ndarray] = []

    def callback(intermediate_result: scipy.optimize.OptimizeResult) -> None:
        objectives.append(float(intermediate_result.fun))
        iterates.append(np.array(intermediate_result.x))

    # With variables fixed by equal bounds and others free, `minimize` prints the
    # callback (`_Patch_Callback_Equal_Variables`); the text is not part of the result.
    with contextlib.redirect_stdout(io.StringIO()):
        result = scipy.optimize.minimize(
            fun,
            x0,
            method="L-BFGS-B",
            bounds=_bounds(lower, upper),
            callback=callback,
            # The stubs type the options as a TypedDict; these are the same keys.
            options=cast(Any, {"maxfun": maxfun, "maxiter": maxiter, **(options or {})}),
        )
    # With all variables fixed, `minimize` returns a result without `jac`, `nit` and
    # `status`; only the fields the result has are recorded.
    fields: dict[str, Callable[[Any], Any]] = {
        "x": np.array,
        "fun": float,
        "jac": np.array,
        "nit": int,
        "nfev": int,
        "status": int,
        "success": bool,
        "message": str,
    }
    outcome = {name: convert(result[name]) for name, convert in fields.items() if name in result}
    outcome["iteration_objectives"] = np.array(objectives)
    outcome["iterates"] = np.array(iterates).reshape(len(iterates), len(x0))
    return outcome


def _bounds(
    lower: np.ndarray, upper: np.ndarray
) -> Optional[list[tuple[Optional[float], Optional[float]]]]:
    """Return the ``bounds`` of ``minimize`` for the pairs ``(lower[i], upper[i])``.

    A lower bound of -inf and an upper bound of inf are ``None``, every other value (NaN,
    the other infinity) is passed as it is. No pairs are ``bounds=None``.
    """
    pairs = [
        (None if low == -math.inf else low, None if high == math.inf else high)
        for low, high in zip(lower.tolist(), upper.tolist(), strict=True)
    ]
    return pairs or None


def minimize_evaluations(
    x0: np.ndarray, lower: np.ndarray, upper: np.ndarray, options: dict[str, Any]
) -> dict[str, Any]:
    """Count the evaluations of ``x * x`` (summed) by L-BFGS-B until it returns or raises.

    The bounds are those of ``minimize_lbfgsb``. Returns the number of evaluations, the
    points they were asked at (one row each: a fixed variable is passed as its lower
    bound, with the sign of its zero) and the outcome: the message of the result, or
    ``"<class>: <message>"`` of the exception.
    """
    square = _test_function("quadratic", np.ones(len(x0)), np.zeros(len(x0)), 0.0)
    evaluations = 0
    points: list[np.ndarray] = []

    def counted(x: np.ndarray) -> float:
        nonlocal evaluations
        evaluations += 1
        points.append(np.array(x, dtype=np.float64))
        return square(x)

    try:
        result = scipy.optimize.minimize(
            counted,
            x0,
            method="L-BFGS-B",
            bounds=_bounds(lower, upper),
            # The stubs type the options as a TypedDict; these are the same keys.
            options=cast(Any, options),
        )
        outcome = str(result.message)
    except Exception as error:  # noqa: BLE001 - the exception is the recorded outcome
        outcome = f"{type(error).__name__}: {error}"
    asked = np.zeros((len(points), len(x0)))
    for row, point in enumerate(points):
        asked[row] = point
    return {"evaluations": evaluations, "points": asked, "outcome": outcome}


def setulb_script(
    x0: np.ndarray,
    lower: np.ndarray,
    upper: np.ndarray,
    maxcor: int,
    factr: float,
    pgtol: float,
    maxls: int,
    weights: np.ndarray,
    centers: np.ndarray,
    overrides: np.ndarray,
    evaluations: int,
) -> dict[str, Any]:
    """Drive scipy's L-BFGS-B code (``_lbfgsb.setulb``) like its driver, with chosen answers.

    A request for the function and its gradient at ``x`` is answered with
    ``sum(w[i] * d[i] * d[i])`` and ``2 * w[i] * d[i]``, ``d = x - centers``, except where a
    row ``(evaluation, component, value)`` of ``overrides`` replaces component ``component``
    of the gradient (or the function value for -1) of that evaluation (counted from 0). So
    the C code meets values that no smooth function gives. The run ends after
    ``evaluations`` answers (a request after the last one is recorded, not answered) or
    when the C code asks for neither an evaluation nor a new iteration. An infinite bound
    is no bound. Two rows for the same evaluation and component raise a ``ValueError``.

    Returns the task and message codes and the point after each call, the answers in
    order, and the point at the end.
    """
    n = len(x0)
    m = maxcor
    nbd = np.zeros(n, np.int32)
    low_bnd = np.zeros(n)
    upper_bnd = np.zeros(n)
    for i in range(n):
        has_lower = not math.isinf(lower[i])
        has_upper = not math.isinf(upper[i])
        if has_lower:
            low_bnd[i] = lower[i]
        if has_upper:
            upper_bnd[i] = upper[i]
        nbd[i] = {(False, False): 0, (True, False): 1, (True, True): 2, (False, True): 3}[
            (has_lower, has_upper)
        ]
    w = weights.tolist()
    c = centers.tolist()
    replaced: dict[tuple[int, int], float] = {}
    for row in overrides:
        # Evaluations count from 0 and components from -1 (the function value): a key
        # beside that would never be used, and the replay could not tell it from another.
        if not (row[0] >= 0 and row[1] >= -1 and row[0] % 1 == 0 and row[1] % 1 == 0):
            raise ValueError("an override names no evaluation and component")
        key = (int(row[0]), int(row[1]))
        if key in replaced:
            raise ValueError(f"override of evaluation {key[0]}, component {key[1]} given twice")
        replaced[key] = float(row[2])
    x = np.array(x0, dtype=np.float64)
    f = 0.0
    g = np.zeros(n)
    wa = np.zeros(2 * m * n + 5 * n + 11 * m * m + 8 * m)
    iwa = np.zeros(3 * n, dtype=np.int32)
    task = np.zeros(2, dtype=np.int32)
    ln_task = np.zeros(2, dtype=np.int32)
    lsave = np.zeros(4, dtype=np.int32)
    isave = np.zeros(44, dtype=np.int32)
    dsave = np.zeros(29)
    tasks: list[list[int]] = []
    points: list[np.ndarray] = []
    values: list[float] = []
    gradients: list[list[float]] = []
    while True:
        # scipy-stubs types f and g as int arrays; scipy's driver passes floats.
        setulb: Any = _lbfgsb.setulb
        setulb(
            m,
            x,
            low_bnd,
            upper_bnd,
            nbd,
            f,
            g,
            factr,
            pgtol,
            wa,
            iwa,
            task,
            lsave,
            isave,
            dsave,
            maxls,
            ln_task,
        )
        tasks.append([int(task[0]), int(task[1])])
        points.append(x.copy())
        if task[0] == 3 and len(values) < evaluations:
            k = len(values)
            point = x.tolist()
            f = 0.0
            gradient = []
            for i in range(n):
                d = point[i] - c[i]
                f += w[i] * d * d
                gradient.append(replaced.get((k, i), 2.0 * w[i] * d))
            f = replaced.get((k, -1), f)
            values.append(f)
            gradients.append(gradient)
            g = np.array(gradient)
        elif task[0] != 1:
            break
    return {
        "tasks": np.array(tasks, dtype=np.int64),
        "points": np.array(points),
        "values": np.array(values),
        "gradients": np.array(gradients).reshape(len(values), n),
        "x": x,
    }


# --- wrappers: the reference ---------------------------------------------------------


def cap_outliers(data: np.ndarray, sigma: int) -> np.ndarray:
    """Call ``PricePredictionProviderBase._cap_outliers``."""
    return _PROVIDER._cap_outliers(data, sigma)


def predict_ets(history: np.ndarray, seasonal_periods: int, hours: int) -> np.ndarray:
    """Call ``PricePredictionProviderBase._predict_ets``."""
    return _PROVIDER._predict_ets(history, seasonal_periods, hours)


def fit_trace(history: np.ndarray, seasonal_periods: int, hours: int) -> dict[str, Any]:
    """Run the steps of ``_predict_ets`` and return what each one produced.

    ``scipy.optimize.minimize`` is watched while statsmodels calls it: its start vector, the
    whole parameter vector of the smoother at that point (``HoltWintersArgs.p``, with the
    damping ``phi`` that the smoother without trend does not read), the objective there and
    after each iteration, and its result before statsmodels transforms it.
    """
    watched: dict[str, Any] = {}
    original = sm_model.minimize

    def watching_minimize(fun: Any, x0: np.ndarray, **kwargs: Any) -> Any:
        objectives: list[float] = []

        def callback(intermediate_result: scipy.optimize.OptimizeResult) -> None:
            objectives.append(float(intermediate_result.fun))

        watched["start"] = np.array(x0, copy=True)
        watched["parameters"] = np.array(kwargs["args"][0].p, copy=True)
        watched["start_objective"] = float(fun(np.array(x0, copy=True), *kwargs["args"]))
        result = original(fun, x0, callback=callback, **kwargs)
        watched["optimum"] = np.array(result.x, copy=True)
        watched["objective"] = float(result.fun)
        watched["nit"] = int(result.nit)
        watched["nfev"] = int(result.nfev)
        watched["status"] = int(result.status)
        watched["message"] = str(result.message)
        watched["iteration_objectives"] = np.array(objectives)
        return result

    clean_history = _PROVIDER._cap_outliers(history)
    sm_model.minimize = watching_minimize
    try:
        model = sm_model.ExponentialSmoothing(
            clean_history, seasonal="add", seasonal_periods=seasonal_periods
        )
        fitted = model.fit()
    finally:
        sm_model.minimize = original
    forecast = fitted.forecast(hours)
    if not np.array_equal(forecast, predict_ets(history, seasonal_periods, hours), equal_nan=True):
        raise RuntimeError("fit_trace does not follow _predict_ets")
    return {
        "initial_level": float(model._initial_level),
        "initial_seasonal": np.asarray(model._initial_seasonal),
        **watched,
        "smoothing_level": float(fitted.params["smoothing_level"]),
        "smoothing_seasonal": float(fitted.params["smoothing_seasonal"]),
        "level": float(fitted.params["initial_level"]),
        "seasons": np.array(fitted.params["initial_seasons"]),
        "forecast": forecast,
    }


# --- inputs --------------------------------------------------------------------------


def _rough(rng: np.random.Generator, count: int) -> np.ndarray:
    """Return values of mixed sign and magnitude that use all bits of a double."""
    return rng.standard_normal(count) * 10.0 ** rng.integers(-3, 4, count)


def _real_prices() -> dict[str, np.ndarray]:
    """Return the two days of real prices of the test data in amount/Wh, as the providers scale them.

    The files are those of the checkout the reference is imported from, whose ``tests/``
    the recorder compares with the reference commit.
    """
    testdata = reference.source_checkout() / "tests" / "testdata"
    with (testdata / "elecpriceforecast_akkudoktor_1.json").open(encoding="utf-8") as file:
        akkudoktor = json.load(file)
    with (testdata / "elecpriceforecast_energycharts.json").open(encoding="utf-8") as file:
        energycharts = json.load(file)
    return {
        # prediction/elecpriceakkudoktor.py:149
        "akkudoktor": np.array(
            [value["marketpriceEurocentPerKWh"] / (100 * 1000) for value in akkudoktor["values"]]
        ),
        # prediction/elecpriceenergycharts.py:248
        "energycharts": np.array([price / 1_000_000 for price in energycharts["price"]]),
    }


def _prices(rng: np.random.Generator, count: int, slots_per_hour: int, noise: float) -> np.ndarray:
    """Return a price-like series: the real day profile, a weekend dip, a drift and noise.

    Args:
        rng: Source of the noise.
        count: Number of values.
        slots_per_hour: Values per hour; the day profile is repeated within the hour.
        noise: Standard deviation of the noise relative to the mean price.
    """
    day = _real_prices()["akkudoktor"][:24]
    slot = np.arange(count)
    hour = slot // slots_per_hour
    profile = day[hour % 24]
    weekend = np.where((hour // 24) % 7 >= 5, 0.8, 1.0)
    drift = 1.0 + 0.1 * np.sin(slot / (97.0 * slots_per_hour))
    return profile * weekend * drift + noise * day.mean() * rng.standard_normal(count)


# --- cases: BLAS and LAPACK ----------------------------------------------------------

# Lengths around the block sizes of the kernels (4, 8, 16) and long ones. scipy's wrappers
# refuse empty vectors.
_LENGTHS = [*range(1, 41), 47, 48, 49, 63, 64, 65, 100, 127, 128, 129, 255, 256, 333, 1000]
_SHORT_LENGTHS = [*range(1, 41), 47, 48, 49, 64, 65, 100]


def _blas_cases() -> list[Case]:
    rng = np.random.default_rng(SEED + 1)
    lengths = np.array(_LENGTHS * 2)
    total = int(lengths.sum())
    x = _rough(rng, total)
    y = _rough(rng, total)

    ddot_case = Case(
        "holtwinters/openblas/ddot",
        ddot,
        "ddot of scipy's OpenBLAS for vectors of each length from 1 to 40 and around the "
        "block sizes, twice, rough values.",
    )
    ddot_case.call("rough vectors", x, y, lengths)
    # A copy: the alias would add nothing, ddot only reads.
    ddot_case.call("a vector with itself", x, x.copy(), lengths)
    # Above 10000 values OpenBLAS splits the sum over its threads; the recorder pins one.
    # Cancelling values first: the sum in one thread is 8749, in several threads another.
    cancelling = np.ones(20001)
    cancelling[[0, 1, 10001, 10002]] = [1e16, -1e16, 1e16, -1e16]
    long_lengths = np.array([10001, 10000])
    ddot_case.call("10001 and 10000 values, cancelling", cancelling, np.ones(20001), long_lengths)

    dot = Case(
        "holtwinters/openblas/numpy_dot",
        numpy_dot,
        "The product of two vectors by numpy (its own OpenBLAS), as the objective computes "
        "the sum of squared errors: the lengths of the ddot case and empty vectors.",
    )
    dot.call("rough vectors", x, y, lengths)
    dot.call("a vector with itself", x, x.copy(), lengths)
    dot.call("empty vectors", x[:5], y[:5], np.array([0, 5, 0]))
    dot.call("10001 and 10000 values, cancelling", cancelling, np.ones(20001), long_lengths)

    # NaN and infinities alone, times zero, against each other, in the blocks of 16 and
    # in the rest (found by the review: the cases had finite values only).
    pieces = [
        ([math.inf], [2.0]),
        ([math.inf], [0.0]),
        ([math.nan], [1.0]),
        ([math.inf, -math.inf], [1.0, 1.0]),
        ([1.0, math.inf, 2.0], [0.5, -1.5, 0.25]),
    ]
    rough = np.random.default_rng(SEED + 11)
    for count, place, value, in_y in (
        (16, 3, math.inf, False),
        (17, 16, -math.inf, False),
        (33, 20, math.nan, False),
        (33, 5, math.inf, True),
        (32, 31, -math.inf, True),
    ):
        left = _rough(rough, count)
        right = _rough(rough, count)
        (right if in_y else left)[place] = value
        pieces.append((left.tolist(), right.tolist()))
    not_finite_x = np.concatenate([left for left, _ in pieces])
    not_finite_y = np.concatenate([right for _, right in pieces])
    piece_lengths = np.array([len(left) for left, _ in pieces])
    ddot_case.call("NaN and infinities", not_finite_x, not_finite_y, piece_lengths)
    dot.call("NaN and infinities", not_finite_x, not_finite_y, piece_lengths)

    short = np.array(_SHORT_LENGTHS)
    short_total = int(short.sum())
    daxpy_case = Case(
        "holtwinters/openblas/daxpy",
        daxpy,
        "daxpy of scipy's OpenBLAS for vectors of each length from 1 to 40 and around the "
        "block size, and factors of 0, 1 and -1 (a factor of 0 leaves y as it is, also "
        "where x is not finite).",
    )
    daxpy_case.call(
        "rough vectors", _rough(rng, len(short)), x[:short_total], y[:short_total], short
    )
    special = np.array([0.0, 1.0, -1.0, -0.0] * len(short))[: len(short)]
    daxpy_case.call("factors 0, 1 and -1", special, x[:short_total], y[:short_total], short)
    daxpy_case.call(
        "factor 0, x not finite, y a negative zero",
        np.array([0.0, 0.0]),
        np.array([math.inf, math.nan, 1.0]),
        np.array([1.0, 2.0, -0.0]),
        np.array([2, 1]),
    )

    dnrm2_case = Case(
        "holtwinters/openblas/dnrm2",
        dnrm2,
        "dnrm2 of scipy's OpenBLAS (x87 code with 80 bit sums) for the lengths of the ddot "
        "case; values near the limits of a double, zeros, NaN and infinity.",
    )
    dnrm2_case.call("rough vectors", x, lengths)
    edge_lengths = np.array([1, 2, 3, 8, 9, 2, 5, 4, 3, 3, 1, 2])
    edges = np.concatenate(
        [
            [-3.5],
            [1e200, 1e200],
            [1e-200, 3e-200, 2e-200],
            np.full(8, 1.7e308),
            np.full(9, 5e-324),
            [0.0, -0.0],
            [0.0, 1.5, 0.0, -2.5, 0.0],
            [3.0, 4.0, math.nan, 1.0],
            [math.inf, 1.0, 2.0],
            [-math.inf, math.nan, 2.0],
            [math.nan],
            [1.7976931348623157e308, 1.7976931348623157e308],
        ]
    )
    dnrm2_case.call("limits, zeros, NaN and infinity", edges, edge_lengths)
    # Vectors for which the order of the four running sums decides the last bit (found by
    # a search over seeds; in general the rounding to a double hides the order).
    for seed in (6455, 38805):
        count = 9 + seed % 31
        dnrm2_case.call(
            f"order of the sums, seed {seed}",
            _rough(np.random.default_rng(seed), count),
            np.array([count]),
        )
    # Found by the review: the last addend is exactly 64 binary digits below the sum.
    dnrm2_case.call(
        "an addend 64 binary digits below the sum",
        np.array([1.075719633198623, 1.09535535422596, 3.898888139558604e-10]),
        np.array([3]),
    )

    dscal_case = Case(
        "holtwinters/openblas/dscal",
        dscal,
        "dscal of scipy's OpenBLAS for the lengths of the daxpy case, rough factors and the "
        "factors 0, 1, -1, NaN and infinity, also on vectors with NaN and infinity (the "
        "public dscal multiplies by 0: an infinity becomes NaN).",
    )
    dscal_case.call("rough factors", _rough(rng, len(short)), x[:short_total], short)
    special = np.array([0.0, 1.0, -1.0, -0.0, math.nan, math.inf] * len(short))[: len(short)]
    dscal_case.call("factors 0, 1, -1, NaN and infinity", special, x[:short_total], short)
    not_finite = np.array([math.inf, -math.inf, math.nan, 1.0, -0.0])
    dscal_case.call(
        "vectors with NaN and infinity",
        np.array([0.0, -0.0, 1.0, -1.0, 2.5, math.nan]),
        np.tile(not_finite, 6),
        np.full(6, 5),
    )

    shapes = np.array(
        [(rows, columns) for rows in range(1, 21) for columns in (*range(1, 10), 12, 13)]
    )
    count = len(shapes)
    alphas = np.where(np.arange(count) % 2 == 0, 1.0, -1.0)
    a_values = _rough(rng, int((shapes[:, 0] * shapes[:, 1]).sum()))
    x_values = _rough(rng, int(shapes[:, 0].sum()))
    y_values = _rough(rng, int(shapes[:, 1].sum()))
    dgemv_case = Case(
        "holtwinters/openblas/dgemv",
        dgemv,
        "dgemv of scipy's OpenBLAS, transposed, with the factors 1 and -1 and beta 1 (the "
        "only ones the port takes): 1 to 20 rows and 1 to 13 columns, rough values, y "
        "contiguous and with a stride (the stride of dpotrf).",
    )
    for incy in (1, 3):
        dgemv_case.call(
            f"1 to 20 rows, y with stride {incy}",
            a_values,
            x_values,
            y_values,
            shapes,
            alphas if incy == 1 else -alphas,
            incy,
        )
    # NaN and infinities in the matrix, in x and in y (found by the review: the cases had
    # finite values only). Each entry: rows, columns and the places (column-major index of
    # the matrix, or "x" and "y" with an index) that are not finite.
    rough = np.random.default_rng(SEED + 12)
    not_finite_shapes = []
    a_parts, x_parts, y_parts = [], [], []
    for rows, columns, places in (
        (1, 1, [("a", 0, math.inf)]),
        (2, 1, [("a", 0, math.inf), ("x", 0, 0.0)]),
        (4, 2, [("a", 1, math.inf), ("a", 2, -math.inf)]),
        (5, 3, [("x", 4, math.nan)]),
        (3, 2, [("y", 1, math.inf)]),
        (8, 3, [("a", 9, -math.inf)]),
        (9, 2, [("a", 17, math.inf), ("y", 0, -math.inf)]),
        (13, 4, [("a", 30, math.nan), ("x", 2, math.inf)]),
    ):
        matrix = _rough(rough, rows * columns)
        vector = _rough(rough, rows)
        start = _rough(rough, columns)
        for where, index, value in places:
            {"a": matrix, "x": vector, "y": start}[where][index] = value
        if (rows, columns) == (1, 1):
            vector[0] = start[0] = 1.0
        not_finite_shapes.append((rows, columns))
        a_parts.append(matrix)
        x_parts.append(vector)
        y_parts.append(start)
    signs = np.where(np.arange(len(not_finite_shapes)) % 2 == 0, 1.0, -1.0)
    for incy in (1, 3):
        dgemv_case.call(
            f"NaN and infinities, y with stride {incy}",
            np.concatenate(a_parts),
            np.concatenate(x_parts),
            np.concatenate(y_parts),
            np.array(not_finite_shapes),
            signs if incy == 1 else -signs,
            incy,
        )
    return [ddot_case, dot, daxpy_case, dnrm2_case, dscal_case, dgemv_case]


def _lapack_cases() -> list[Case]:
    rng = np.random.default_rng(SEED + 2)
    dpotrf_case = Case(
        "holtwinters/openblas/dpotrf",
        dpotrf,
        "Cholesky factors of positive definite matrices of 1 to 12 rows of different "
        "scale (unblocked code of OpenBLAS), and matrices that are not positive definite.",
    )
    for size in range(1, 13):
        for number in range(3):
            factor = rng.standard_normal((size + 2, size))
            matrix = factor.T @ factor * 10.0 ** rng.integers(-4, 5)
            dpotrf_case.call(f"{size} rows, matrix {number}", matrix)
    for size, at in ((1, 0), (4, 0), (5, 2), (9, 8), (10, 5)):
        factor = rng.standard_normal((size + 2, size))
        matrix = factor.T @ factor
        matrix[at, at] = -matrix[at, at]
        dpotrf_case.call(f"{size} rows, not positive definite at {at}", matrix)
    singular = np.ones((3, 3))
    dpotrf_case.call("3 rows of ones", singular)
    dpotrf_case.call("1 row, zero", np.zeros((1, 1)))
    dpotrf_case.call("2 rows with NaN", np.array([[1.0, 0.5], [0.5, math.nan]]))
    # An infinite diagonal: the row is scaled by 1 / inf = 0, and potf2_U.c scales with
    # the flag that writes zeros for a zero factor (inf * 0 would be NaN).
    dpotrf_case.call("2 rows, infinite diagonal", np.array([[math.inf, 1.0], [1.0, 2.0]]))
    dpotrf_case.call(
        "2 rows, infinite diagonal and row", np.array([[math.inf, math.inf], [0.0, 0.0]])
    )
    dpotrf_case.call(
        "3 rows, infinite diagonal, row with NaN",
        np.array([[math.inf, math.nan, -math.inf], [0.0, 4.0, 1.0], [0.0, 0.0, 9.0]]),
    )
    dpotrf_case.call(
        "3 rows, infinite second diagonal",
        np.array([[4.0, 2.0, 1.0], [2.0, math.inf, 3.0], [1.0, 3.0, 5.0]]),
    )

    dtrtrs_case = Case(
        "holtwinters/openblas/dtrtrs",
        dtrtrs,
        "Solutions with upper triangular matrices: one right hand side (1 to 40 rows, "
        "level 2 code, both systems up to 24 rows, then one per size) and several (1 to 10 rows and 2 to 11 right hand sides, level 3 "
        "code), plain and transposed, and matrices with a zero or a NaN on the diagonal.",
    )
    for size in range(1, 25):
        for trans in (0, 1):
            matrix = np.triu(rng.standard_normal((size, size))) + 2.0 * np.eye(size)
            matrix *= 10.0 ** rng.integers(-2, 3)
            dtrtrs_case.call(
                f"{size} rows, one right hand side, trans {trans}",
                matrix,
                _rough(rng, size),
                trans,
            )
    for size in range(1, 11):
        for sides in sorted({2, 3, size, size + 1, 8, 9}):
            matrix = np.triu(rng.standard_normal((size, size))) + 2.0 * np.eye(size)
            matrix *= 10.0 ** rng.integers(-2, 3)
            sides_values = _rough(rng, size * sides).reshape(size, sides)
            dtrtrs_case.call(
                f"{size} rows, {sides} right hand sides, trans 1", matrix, sides_values, 1
            )
    for size, at, sides in ((1, 0, 1), (5, 2, 1), (5, 4, 3), (20, 0, 1)):
        matrix = np.triu(rng.standard_normal((size, size))) + 2.0 * np.eye(size)
        matrix[at, at] = 0.0
        right = _rough(rng, size * sides).reshape(size, sides)
        dtrtrs_case.call(
            f"{size} rows, zero at {at}, {sides} right hand sides",
            matrix,
            right[:, 0].copy() if sides == 1 else right,
            1,
        )

    # A NaN on the diagonal: dtrtrs looks for a zero with SSE2 minima, in which a NaN
    # counts or not by its position.
    for size, places, zeros in (
        (1, (0,), (None,)),
        (2, (0, 1), (None, 0, 1)),
        (3, (0, 1, 2), (None, 0, 2)),
        (5, (0, 1, 2, 3, 4), (None, 0, 4)),
        (8, (0, 1, 2, 3, 4, 5, 6, 7), (None, 0, 7)),
        (9, (0, 1, 2, 3, 4, 5, 6, 7, 8), (None, 0, 8)),
        (17, (0, 7, 8, 15, 16), (None, 0, 9, 16)),
        (20, (3, 12, 19), (None, 1, 17)),
    ):
        for place in places:
            for zero in zeros:
                matrix = np.triu(rng.standard_normal((size, size))) + 2.0 * np.eye(size)
                matrix[place, place] = math.nan
                if zero is not None and zero != place:
                    matrix[zero, zero] = 0.0
                dtrtrs_case.call(
                    f"{size} rows, NaN at {place}, zero at {zero}",
                    matrix,
                    _rough(rng, size),
                    (place + size) % 2,
                )
    for place, zero in ((2, None), (2, 4), (4, 0)):
        matrix = np.triu(rng.standard_normal((5, 5))) + 2.0 * np.eye(5)
        matrix[place, place] = math.nan
        if zero is not None:
            matrix[zero, zero] = 0.0
        dtrtrs_case.call(
            f"5 rows, NaN at {place}, zero at {zero}, 3 right hand sides",
            matrix,
            _rough(rng, 15).reshape(5, 3),
            1,
        )

    # Infinities on and above the diagonal and in the right hand side (found by the review:
    # the cases had NaN, no infinity). The matrices and right hand sides come from their
    # own generator, so the cases after these keep their values.
    infinite = np.random.default_rng(SEED + 13)
    infinities: tuple[tuple[int, int, float], ...]
    for size, infinities, sides in (
        (1, ((0, 0, math.inf),), 1),
        (3, ((1, 1, math.inf),), 1),
        (3, ((0, 2, -math.inf),), 1),
        (5, ((4, 4, -math.inf), (0, 3, math.inf)), 1),
        (9, ((2, 2, math.inf),), 1),
        (4, ((3, 3, math.inf),), 3),
        (4, ((0, 1, -math.inf),), 3),
        (6, (), 2),
    ):
        matrix = np.triu(infinite.standard_normal((size, size))) + 2.0 * np.eye(size)
        for row, column, value in infinities:
            matrix[row, column] = value
        right = _rough(infinite, size * sides).reshape(size, sides)
        if not infinities:
            right[size // 2, 1] = math.inf
        for trans in (0, 1) if sides == 1 else (1,):
            dtrtrs_case.call(
                f"{size} rows, infinities {infinities or 'in b'}, {sides} right hand sides, "
                f"trans {trans}",
                matrix,
                right[:, 0].copy() if sides == 1 else right,
                trans,
            )

    # Up to the largest size the port solves in one block (MAX_ROWS_ONE_SIDE).
    for size in range(25, 41):
        trans = size % 2
        matrix = np.triu(rng.standard_normal((size, size))) + 2.0 * np.eye(size)
        matrix *= 10.0 ** rng.integers(-2, 3)
        dtrtrs_case.call(
            f"{size} rows, one right hand side, trans {trans}",
            matrix,
            _rough(rng, size),
            trans,
        )

    pinv = Case(
        "holtwinters/openblas/trend_design_pinv",
        trend_design_pinv,
        "The pseudo-inverse of the design matrix of ten points (ones and 1 to 10), a "
        "constant of _initialization_heuristic. Its bits belong to numpy's LAPACK.",
    )
    pinv.call("constant")
    return [dpotrf_case, dtrtrs_case, pinv]


# --- cases: statsmodels --------------------------------------------------------------


def _series_kinds(rng: np.random.Generator, count: int) -> dict[str, np.ndarray]:
    """Return series of ``count`` values that reach the branches of the rolling mean."""
    rough = _rough(rng, count)
    positive = np.abs(rough) + 1e-9
    steps = np.repeat(_rough(rng, count // 3 + 1), 3)[:count]
    flat_start = rough.copy()
    flat_start[: count // 2] = rough[0]
    flat_end = rough.copy()
    flat_end[count // 2 :] = rough[-1]
    tiny = np.full(count, 5e-324)
    tiny[::3] = 1e-323
    return {
        "rough": rough,
        "positive": positive,
        "negative": -positive,
        "constant": np.full(count, 0.1 + 0.2),
        "constant negative": np.full(count, -0.3),
        "zeros": np.zeros(count),
        "steps of three": steps,
        "flat start": flat_start,
        "flat end": flat_end,
        "smallest doubles": tiny,
        "smooth": 0.00009 + 0.00003 * np.sin(np.arange(count) / 3.7),
    }


def _pandas_cases() -> list[Case]:
    rng = np.random.default_rng(SEED + 8)
    rolling = Case(
        "holtwinters/pandas/rolling_mean",
        rolling_mean,
        "The rolling mean of pandas (one sum with Kahan compensation for the values that "
        "enter and leave): windows of 1 to 24 and 168 values, centered or not, series that "
        "reach its repairs (equal values, one sign with a mean of the other sign), NaN and "
        "infinity, series shorter than the window.",
    )
    for window, count in ((1, 9), (2, 30), (3, 30), (4, 31), (7, 40), (24, 100), (168, 400)):
        for center in (True, False):
            rolling.call(
                f"window {window}, center {center}, rough", _rough(rng, count), window, center
            )
    for name, values in _series_kinds(rng, 40).items():
        for window in (2, 5, 12):
            rolling.call(f"window {window}, centered, {name}", values, window, True)
    # Positive values of very different size: the sum of small ones that follow large ones
    # can come out negative, and pandas then returns 0 (seeds found by a search).
    for seed in (35, 79, 331, 602, 648):
        source = np.random.default_rng(seed)
        window = int(source.integers(2, 9))
        scale = 10.0 ** source.integers(-18, 1, 40).astype(float)
        values = np.abs(source.standard_normal(40)) * np.where(
            np.arange(40) % (2 * window) < window, 1.0, scale
        )
        rolling.call(f"window {window}, positive values, seed {seed}", values, window, True)
        rolling.call(f"window {window}, negative values, seed {seed}", -values, window, True)
    broken = _rough(rng, 30)
    broken[[4, 5, 17]] = [math.nan, math.inf, -math.inf]
    rolling.call("window 3, NaN and infinity", broken, 3, True)
    rolling.call("window 4, not centered, NaN and infinity", broken, 4, False)
    rolling.call("window 5, three values", _rough(rng, 3), 5, True)
    rolling.call("window 2, one value", _rough(rng, 1), 2, False)
    rolling.call("window 3, no values", _rough(rng, 0), 3, True)
    return [rolling]


def _initialization_cases() -> list[Case]:
    rng = np.random.default_rng(SEED + 3)
    heuristic = Case(
        "holtwinters/initialization/initialization_heuristic",
        sm_initialization._initialization_heuristic,
        "Initial level and seasonal values for even and odd seasonal periods, 2 to 5 "
        "cycles and more, and series that reach the branches of pandas' rolling mean "
        "(equal neighbours, one sign, zeros). Too short and not finite series raise.",
    )
    for periods, counts in (
        (2, (12, 13, 30)),
        (3, (12, 14)),
        (4, (14, 15, 16, 17, 40)),
        (5, (14, 26)),
        (7, (16, 21, 50)),
        (12, (24, 25, 36, 59, 61, 100)),
        (24, (48, 49, 71, 72, 73, 120, 121, 300)),
        (25, (50, 77)),
        (96, (192, 193, 500)),
        (168, (336, 337, 841)),
    ):
        for count in counts:
            kinds = _series_kinds(rng, count)
            names = list(kinds) if periods in (4, 5, 24) and count == counts[-1] else ["rough"]
            for name in names:
                heuristic.call(
                    f"period {periods}, {count} values, {name}",
                    kinds[name],
                    False,
                    "add",
                    periods,
                )
    series = _rough(rng, 60)
    heuristic.call("9 values", series[:9], False, "add", 2)
    heuristic.call("less than two cycles", series[:47], False, "add", 24)
    heuristic.call("less than 10 values without the edges", series[:13], False, "add", 4)
    broken = series.copy()
    broken[20] = math.nan
    heuristic.call("a NaN", broken, False, "add", 24)
    broken[20] = math.inf
    heuristic.call("an infinity", broken, False, "add", 24)
    heuristic.call("only NaN", np.full(60, math.nan), False, "add", 24)

    simple = Case(
        "holtwinters/initialization/initialization_simple",
        sm_initialization._initialization_simple,
        "Initial level and seasonal values of the simple method, which statsmodels uses "
        "for fewer than 10 + 2 * (seasonal_periods // 2) values.",
    )
    for periods, count in ((2, 4), (2, 11), (3, 6), (3, 11), (5, 10), (5, 13), (9, 18), (8, 17)):
        simple.call(f"period {periods}, {count} values", _rough(rng, count), False, "add", periods)
    simple.call("less than two cycles", series[:5], False, "add", 3)
    simple.call("a NaN", np.array([1.0, math.nan, 3.0, 4.0]), False, "add", 2)
    return [heuristic, simple]


def _smoother_cases() -> list[Case]:
    rng = np.random.default_rng(SEED + 4)
    smoother = Case(
        "holtwinters/smoother/holt_win_add",
        holt_win_add,
        "Errors of the additive seasonal smoother and their sum of squares, with the "
        "parameters as they are (grid search) and transformed (minimizer), for rough "
        "values and for parameters at and outside the bounds.",
    )
    bounds = np.array([[0.0, 1.0], [0.0, 1.0], [0.0, 1.0]])
    for periods, count in ((2, 5), (3, 17), (7, 40), (24, 100), (24, 48), (168, 400)):
        y = _rough(rng, count)
        full = np.array([1, 0, 1, 1, 0, 0] + [1] * periods, dtype=np.int64)
        grid = np.array([1, 0, 1, 0, 0, 0] + [0] * periods, dtype=np.int64)
        for transform in (False, True):
            p = np.concatenate([[0.3, math.nan, 0.2, 1.5, math.nan, 1.0], _rough(rng, periods)])
            x = np.concatenate([rng.uniform(0.0, 1.0, 2), _rough(rng, 1 + periods)])
            smoother.call(
                f"period {periods}, {count} values, all free, transform {transform}",
                x,
                full,
                p,
                bounds,
                y,
                periods,
                transform,
            )
            smoother.call(
                f"period {periods}, {count} values, grid, transform {transform}",
                rng.uniform(0.0, 1.0, 2),
                grid,
                p.copy(),
                bounds,
                y,
                periods,
                transform,
            )
    y = _rough(rng, 30)
    full = np.array([1, 0, 1, 1, 0, 0] + [1] * 4, dtype=np.int64)
    for name, alpha, gamma in (
        ("at the lower bounds", 0.0, 0.0),
        ("at the upper bounds", 1.0, 1.0),
        ("outside the bounds", -0.5, 1.5),
        ("NaN", math.nan, 0.5),
    ):
        for transform in (False, True):
            p = np.concatenate([[0.3, math.nan, 0.2, 1.5, math.nan, 1.0], _rough(rng, 4)])
            x = np.concatenate([[alpha, gamma], _rough(rng, 5)])
            smoother.call(f"{name}, transform {transform}", x, full, p, bounds, y, 4, transform)

    brute = Case(
        "holtwinters/brute/setup_brute",
        sm_model.ExponentialSmoothing._setup_brute,
        "The grid of smoothing level and seasonal smoothing that the fit searches for "
        "start values (no trend).",
    )
    selected = np.array([True, False, True, False, False, False] + [False] * 24)
    brute.call("level and seasonal", selected, bounds, 0.5 / 24)
    return [smoother, brute]


# --- cases: scipy --------------------------------------------------------------------


def _scipy_cases() -> list[Case]:
    rng = np.random.default_rng(SEED + 5)
    inf = math.inf

    grad = Case(
        "holtwinters/scipy/gradient",
        gradient,
        "The finite-difference gradient of test functions: without bounds, with a point "
        "inside, at and next to its bounds (the step turns round or shrinks), and values "
        "so large that the step of 1e-8 is lost.",
    )
    size = 6
    weights = rng.uniform(0.5, 3.0, size)
    centers = _rough(rng, size)
    free = (np.full(size, -inf), np.full(size, inf))
    grad.call("quadratic, no bounds", "quadratic", _rough(rng, size), *free, weights, centers, 0.3)
    grad.call(
        "rosenbrock, no bounds",
        "rosenbrock",
        rng.uniform(-2, 2, size),
        *free,
        weights,
        centers,
        0.0,
    )
    lower = np.array([0.0, 0.0, -inf, -1.0, 0.0, 0.5])
    upper = np.array([1.0, 1.0, inf, inf, 1e-9, 0.5 + 4e-9])
    grad.call(
        "quadratic, at and next to bounds",
        "quadratic",
        np.array([0.0, 1.0, 0.25, -1.0, 6e-10, 0.5 + 1e-9]),
        lower,
        upper,
        weights,
        centers,
        0.3,
    )
    grad.call(
        "quadratic, just inside the upper bounds",
        "quadratic",
        np.array([1.0 - 5e-9, 1.0 - 1e-8, 0.25, 3.0, 9.9e-10, 0.5 + 3.9e-9]),
        lower,
        upper,
        weights,
        centers,
        0.3,
    )
    grad.call(
        "quadratic, large values",
        "quadratic",
        np.array([1e9, -1e9, 3e8, -5e7, 1e8, 123456789.0]),
        *free,
        weights,
        centers,
        0.3,
    )
    grad.call("nan", "nan", _rough(rng, size), *free, weights, centers, 0.3)

    minimize = Case(
        "holtwinters/scipy/minimize_lbfgsb",
        minimize_lbfgsb,
        "L-BFGS-B on test functions of 1 to 40 variables: free, with bounds that become "
        "active and release again, with narrow boxes, with a start outside the bounds, "
        "stopped by maxfun and maxiter, with an objective that is NaN everywhere or NaN or "
        "infinite in a part, with bounds that are zeros of either sign, with ties, and with "
        "a step that ends outside a bound (scipy raises).",
    )
    for size in (1, 2, 3, 5, 8, 13, 25, 40):
        weights = rng.uniform(0.5, 3.0, size) * 10.0 ** rng.integers(-2, 3, size)
        centers = rng.standard_normal(size)
        start = rng.standard_normal(size) * 3.0
        free = (np.full(size, -inf), np.full(size, inf))
        minimize.call(
            f"quadratic of {size}, free",
            "quadratic",
            start,
            *free,
            weights,
            centers,
            0.2,
            15000,
            15000,
        )
        lower = np.where(rng.random(size) < 0.6, rng.uniform(-1.5, 0.0, size), -inf)
        upper = np.where(rng.random(size) < 0.6, rng.uniform(0.0, 1.5, size), inf)
        minimize.call(
            f"quadratic of {size}, bounds",
            "quadratic",
            start,
            lower,
            upper,
            weights,
            centers,
            0.2,
            15000,
            15000,
        )
        if size >= 2:
            minimize.call(
                f"rosenbrock of {size}, free",
                "rosenbrock",
                rng.uniform(-1.5, 1.5, size),
                *free,
                weights,
                centers,
                0.0,
                15000,
                15000,
            )
            minimize.call(
                f"rosenbrock of {size}, box",
                "rosenbrock",
                rng.uniform(-1.5, 1.5, size),
                np.full(size, -1.0),
                np.concatenate([[0.5], np.full(size - 1, 0.8)]),
                weights,
                centers,
                0.0,
                15000,
                15000,
            )
    size = 12
    weights = rng.uniform(0.5, 3.0, size)
    centers = rng.standard_normal(size)
    start = rng.standard_normal(size) * 3.0
    free = (np.full(size, -inf), np.full(size, inf))
    # The first two variables in [0, 1] and the others free, as in the Holt-Winters fit.
    lower = np.concatenate([[0.0, 0.0], np.full(size - 2, -inf)])
    upper = np.concatenate([[1.0, 1.0], np.full(size - 2, inf)])
    minimize.call(
        "like the fit", "quadratic", start, lower, upper, weights, centers, 0.2, 15000, 15000
    )
    minimize.call(
        "rosenbrock, maxfun 100", "rosenbrock", start, *free, weights, centers, 0.0, 100, 15000
    )
    minimize.call(
        "rosenbrock, maxiter 7", "rosenbrock", start, *free, weights, centers, 0.0, 15000, 7
    )
    minimize.call(
        "rosenbrock, maxiter 1", "rosenbrock", start, lower, upper, weights, centers, 0.0, 15000, 1
    )
    minimize.call(
        "start at the minimum",
        "quadratic",
        centers.copy(),
        *free,
        weights,
        centers,
        0.0,
        15000,
        15000,
    )
    minimize.call("nan", "nan", start, lower, upper, weights, centers, 0.2, 15000, 15000)
    narrow_low = centers - 1e-9
    narrow_high = centers + 1e-9
    minimize.call(
        "narrow boxes",
        "quadratic",
        start,
        narrow_low,
        narrow_high,
        weights,
        centers,
        0.2,
        15000,
        15000,
    )
    # A function that is infinite or NaN beyond x[0] = 1, with its minimum there: the
    # line search meets values that are not numbers.
    beyond = centers.copy()
    beyond[0] = 3.0
    inside = start.copy()
    inside[0] = 0.5
    for function in ("inf wall", "nan wall"):
        minimize.call(
            f"{function}, free", function, inside, *free, weights, beyond, 0.2, 15000, 15000
        )
        minimize.call(
            f"{function}, like the fit",
            function,
            inside,
            lower,
            upper,
            weights,
            beyond,
            0.2,
            15000,
            15000,
        )
        minimize.call(
            f"{function}, start next to it",
            function,
            np.concatenate([[1.0 - 1e-6], start[1:]]),
            *free,
            weights,
            beyond,
            0.2,
            15000,
            15000,
        )
    # Bounds that are negative zeros and get active: fmax and fmin decide the sign of a zero.
    signs = np.where(np.arange(size) % 2 == 0, -1.0, 1.0)
    for name, zero in (("negative", -0.0), ("positive", 0.0)):
        minimize.call(
            f"bounds at {name} zero",
            "quadratic",
            np.abs(start) * -signs,
            np.where(signs < 0, zero, -inf),
            np.where(signs < 0, inf, zero),
            weights,
            np.abs(centers) * signs,
            0.2,
            15000,
            15000,
        )
    # Equal variables: breakpoints of the projected gradient path that tie.
    for count, coupling in ((6, 0.0), (9, 0.2)):
        minimize.call(
            f"{count} equal variables, coupling {coupling}",
            "quadratic",
            np.full(count, 2.5),
            np.full(count, -1.0),
            np.full(count, 1.0),
            np.full(count, 1.5),
            np.where(np.arange(count) < count // 2, -3.0, 3.0),
            coupling,
            15000,
            15000,
        )
    # Groups of equal variables, found by a search over 30 million problems with the port.
    # The first ends a subspace step a rounding error outside a bound: the line search
    # then starts with an error, the trial point is that step, and scipy raises when it
    # takes the gradient there. In the others fmax and fmin get zeros of both signs.
    grouped = {
        "step that ends outside a bound": (
            4,
            [0.72, 1.53, 2.65, 0.63],
            [4.92, 0.22, 5.0, -2.38],
            [-2.6, -0.02, -0.63, -2.12],
            [2.7, 0.66, 2.2, 2.36],
            [1.92, -0.93, -0.7, -1.93],
            -0.96,
        ),
        "zeros of both signs, 8 variables": (
            2,
            [0.2, 3.68, 2.28, 3.42],
            [-2.12, -0.2, 3.59, 1.0],
            [-0.0, -0.0, -0.0, -0.0],
            [0.52, 2.31, 0.54, 2.15],
            [-2.44, -0.84, 0.96, -0.78],
            -0.52,
        ),
        "zeros of both signs, 12 variables": (
            4,
            [2.18, 3.45, 1.62],
            [-3.88, 1.13, 0.73],
            [-0.0, -0.0, -0.0],
            [2.27, 1.74, 2.22],
            [-0.43, -0.99, -1.92],
            0.93,
        ),
    }
    for name, (
        count,
        group_weights,
        group_centers,
        low,
        high,
        begin,
        group_coupling,
    ) in grouped.items():
        minimize.call(
            name,
            "quadratic",
            np.repeat(begin, count),
            np.repeat(low, count),
            np.repeat(high, count),
            np.repeat(group_weights, count),
            np.repeat(group_centers, count),
            group_coupling,
            15000,
            15000,
        )
        if name.startswith("zeros"):
            minimize.call(
                f"{name}, mirrored",
                "quadratic",
                -np.repeat(begin, count),
                -np.repeat(high, count),
                np.repeat(low, count),  # the upper bound is a negative zero as well
                np.repeat(group_weights, count),
                -np.repeat(group_centers, count),
                group_coupling,
                15000,
                15000,
            )
    minimize.call(
        "a lower bound above its upper bound",
        "quadratic",
        start,
        np.concatenate([[2.0], np.full(size - 1, -inf)]),
        np.concatenate([[1.0], np.full(size - 1, inf)]),
        weights,
        centers,
        0.2,
        15000,
        15000,
    )
    minimize.call(
        "rosenbrock, long valley",
        "rosenbrock",
        np.full(size, -1.2),
        np.full(size, -2.0),
        np.full(size, 2.0),
        weights,
        centers,
        0.0,
        15000,
        15000,
    )
    _driver_calls(minimize, rng)
    _fixed_variable_calls(minimize)

    evaluations = Case(
        "holtwinters/scipy/minimize_evaluations",
        minimize_evaluations,
        "How often minimize evaluates x * x before it raises or returns: the first "
        "evaluations come before the checks of _minimize_lbfgsb (maxls, kinds of bounds), "
        "none before the checks of minimize (crossed bounds, their number), one for all "
        "variables fixed by bounds.",
    )
    _evaluation_calls(evaluations)

    script = Case(
        "holtwinters/scipy/setulb_script",
        setulb_script,
        "scipy's L-BFGS-B code driven with given function values and gradients instead of a "
        "function: inputs that no smooth function produces reach branches the minimizer "
        "cases do not (see _setulb_scripts).",
    )
    for label, arguments in _setulb_scripts().items():
        script.call(label, **arguments)
    duplicate = _script([1.0], [-inf], [inf], [1.0], [0.0], [(0, 0, 2.0), (0, 0, 0.0)])
    script.call("an override given twice", **duplicate)
    for label, key in (
        ("a negative evaluation", (-1, 0)),
        ("a component below -1", (0, -2)),
        ("an evaluation that is no integer", (0.5, 0)),
        ("a NaN evaluation", (math.nan, 0)),
    ):
        beside = _script([1.0], [-inf], [inf], [1.0], [0.0], [(*key, 2.0), (0, 0, 0.0)])
        script.call(f"an override with {label}", **beside)
    return [grad, minimize, evaluations, script]


def _fixed_variable_calls(minimize: Case) -> None:
    """Record variables fixed by equal bounds, which minimize takes out of the problem.

    All fixed: one evaluation at the lower bounds and a result without ``jac``, ``nit`` and
    ``status``, before any check of _minimize_lbfgsb. Some fixed: the free ones are
    minimized, ``x`` gets the fixed values back and ``jac`` NaN for them.
    """
    inf = math.inf
    nan = math.nan
    weights = np.array([1.25, 0.75, 2.5, 1.5])
    centers = np.array([0.625, -1.375, 2.125, -0.5])
    start = np.array([1.75, 0.375, -2.25, 3.125])
    for label, low, high, options in (
        ("one variable fixed at 1, maxls 0", [1.0], [1.0], {"maxls": 0}),
        ("one variable fixed at inf", [inf], [inf], None),
        ("one variable fixed at -inf", [-inf], [-inf], None),
        ("one variable fixed between -0.0 and 0.0", [-0.0], [0.0], None),
    ):
        minimize.call(
            f"all fixed, {label}",
            "quadratic",
            np.array([0.5]),
            np.array(low),
            np.array(high),
            np.ones(1),
            np.zeros(1),
            0.0,
            15000,
            15000,
            options,
        )
    minimize.call(
        "all fixed by one pair of bounds for 4 variables",
        "quadratic",
        start,
        np.array([0.25]),
        np.array([0.25]),
        weights,
        centers,
        0.3,
        15000,
        15000,
    )
    minimize.call(
        "no variables, one pair of bounds",
        "quadratic",
        np.zeros(0),
        np.array([0.0]),
        np.array([1.0]),
        np.zeros(0),
        np.zeros(0),
        0.0,
        15000,
        15000,
    )
    for label, low, high, options in (
        ("second fixed", [-inf, 0.5, -1.0, -inf], [inf, 0.5, 1.0, 2.0], None),
        ("first and last fixed", [-0.0, -inf, -inf, 3.0], [0.0, inf, 0.0, 3.0], None),
        ("fixed at infinities", [inf, -inf, -2.0, -inf], [inf, inf, 2.0, -inf], None),
        ("second fixed, NaN bounds", [nan, -1.0, nan, -inf], [nan, -1.0, 1.0, nan], None),
        ("second fixed, maxls 0", [-inf, 0.5, -1.0, -inf], [inf, 0.5, 1.0, 2.0], {"maxls": 0}),
        ("second fixed, maxcor 3", [-inf, 0.5, -1.0, -inf], [inf, 0.5, 1.0, 2.0], {"maxcor": 3}),
        (
            "first fixed, lower bound inf and upper NaN",
            [2.0, inf, -inf, -inf],
            [2.0, nan, inf, inf],
            None,
        ),
    ):
        minimize.call(
            f"some fixed, {label}",
            "quadratic",
            start,
            np.array(low),
            np.array(high),
            weights,
            centers,
            0.3,
            15000,
            15000,
            options,
        )


def _evaluation_calls(evaluations: Case) -> None:
    """Record the evaluations of minimize before its checks raise (found by the review)."""
    inf = math.inf
    nan = math.nan
    zero = np.zeros(1)
    for label, low, high, options in (
        ("bounds 0 and 1, maxls 0", [0.0], [1.0], {"maxls": 0}),
        ("lower bound inf and upper NaN", [inf], [nan], {}),
        ("lower bound inf and upper NaN, maxls 0", [inf], [nan], {"maxls": 0}),
        ("lower NaN and upper bound -inf", [nan], [-inf], {}),
        ("lower bound above upper, maxls 0", [1.0], [0.0], {"maxls": 0}),
        ("fixed at 1, maxls 0", [1.0], [1.0], {"maxls": 0}),
        ("bounds 0 and 1", [0.0], [1.0], {}),
        # The function is asked at the lower bound, -0.0, not at the upper one.
        ("fixed between -0.0 and 0.0", [-0.0], [0.0], {}),
        ("fixed between 0.0 and -0.0", [0.0], [-0.0], {}),
    ):
        evaluations.call(label, zero, np.array(low), np.array(high), options)
    # Two bounds without a kind: the error names the first one in the order of the
    # variables, here the pair of -inf.
    evaluations.call(
        "first of 3 fixed, then a pair of -inf and a pair of inf, maxls 0",
        np.array([0.0, 2.0, -3.0]),
        np.array([1.0, nan, inf]),
        np.array([1.0, -inf, nan]),
        {"maxls": 0},
    )
    evaluations.call(
        "two pairs of bounds for one variable",
        zero,
        np.array([0.0, 0.0]),
        np.array([1.0, 1.0]),
        {"maxls": 0},
    )
    evaluations.call(
        "second of 3 fixed, maxls 0",
        np.zeros(3),
        np.array([0.0, 0.5, 0.0]),
        np.array([1.0, 0.5, 1.0]),
        {"maxls": 0},
    )


def _driver_calls(minimize: Case, rng: np.random.Generator) -> None:
    """Record the rules of scipy's driver around the C code: bounds, options, counts."""
    inf = math.inf
    nan = math.nan
    one = np.ones(1)
    free = (np.full(1, -inf), np.full(1, inf))
    minimize.call(
        "stops at exactly maxfun evaluations",
        "quadratic",
        np.zeros(1),
        *free,
        one,
        np.full(1, 2.0),
        0.0,
        6,
        15000,
    )
    # np.clip with arrays of bounds: a -0.0 at a lower bound +0.0 becomes +0.0, a +0.0 at
    # an upper bound -0.0 becomes -0.0; inside the bounds the sign stays.
    for label, start, low, high in (
        ("constant, start -0.0, bounds 0 and 1", -0.0, 0.0, 1.0),
        ("constant, start -0.0, bounds -1 and 1", -0.0, -1.0, 1.0),
        ("constant, start 0.0, bounds -1 and -0.0", 0.0, -1.0, -0.0),
    ):
        minimize.call(
            label,
            "constant",
            np.array([start]),
            np.array([low]),
            np.array([high]),
            one,
            np.zeros(1),
            0.0,
            15000,
            15000,
        )
    # NaN bounds are no bounds (new_bounds_to_old turns them into None).
    minimize.call(
        "x * x, NaN lower bound",
        "quadratic",
        np.zeros(1),
        np.array([nan]),
        one,
        one.copy(),
        np.zeros(1),
        0.0,
        15000,
        15000,
    )
    size = 4
    weights = rng.uniform(0.5, 3.0, size)
    centers = rng.standard_normal(size) * 2.0
    start_vector = rng.standard_normal(size) * 3.0
    minimize.call(
        "NaN bounds",
        "quadratic",
        start_vector,
        np.array([nan, -0.5, nan, -inf]),
        np.array([nan, nan, 0.5, 1.0]),
        weights,
        centers,
        0.2,
        15000,
        15000,
    )
    # A NaN next to an infinity on the wrong side: scipy's table of bound kinds has no
    # entry for it (KeyError), after the first evaluation.
    minimize.call(
        "lower bound inf and upper NaN",
        "quadratic",
        start_vector,
        np.array([inf, -inf, -inf, -inf]),
        np.array([nan, inf, inf, inf]),
        weights,
        centers,
        0.2,
        15000,
        15000,
    )
    minimize.call(
        "lower NaN and upper bound -inf",
        "quadratic",
        start_vector,
        np.array([-inf, nan, -inf, -inf]),
        np.array([inf, -inf, inf, inf]),
        weights,
        centers,
        0.2,
        15000,
        15000,
    )
    minimize.call(
        "lower NaN and upper bound -inf, maxls 0",
        "quadratic",
        start_vector,
        np.array([-inf, nan, -inf, -inf]),
        np.array([inf, -inf, inf, inf]),
        weights,
        centers,
        0.2,
        15000,
        15000,
        {"maxls": 0},
    )
    minimize.call(
        "lower bound above upper, maxls 0",
        "quadratic",
        start_vector,
        np.array([2.0, -inf, -inf, -inf]),
        np.array([1.0, inf, inf, inf]),
        weights,
        centers,
        0.2,
        15000,
        15000,
        {"maxls": 0},
    )
    # The number of bounds: one pair is broadcast, another number is refused.
    minimize.call(
        "one pair of bounds for 4 variables",
        "quadratic",
        start_vector,
        np.array([-1.0]),
        np.array([1.0]),
        weights,
        centers,
        0.2,
        15000,
        15000,
    )
    minimize.call(
        "one pair of bounds with NaN for 4 variables",
        "quadratic",
        start_vector,
        np.array([nan]),
        np.array([1.0]),
        weights,
        centers,
        0.2,
        15000,
        15000,
    )
    minimize.call(
        "two pairs of bounds for 4 variables",
        "quadratic",
        start_vector,
        np.array([-1.0, 0.0]),
        np.array([1.0, 2.0]),
        weights,
        centers,
        0.2,
        15000,
        15000,
    )
    minimize.call(
        "two pairs of bounds for 4 variables, lower above upper",
        "quadratic",
        start_vector,
        np.array([-1.0, 3.0]),
        np.array([1.0, 2.0]),
        weights,
        centers,
        0.2,
        15000,
        15000,
    )
    # Five empty arrays: one array passed five times would be recorded as aliases.
    minimize.call("no variables", "quadratic", *(np.zeros(0) for _ in range(5)), 0.0, 15000, 15000)
    # Options: the C code refuses some (an error result), the driver one (maxls).
    lower = np.array([-inf, -0.5, 0.0, -inf])
    upper = np.array([inf, 0.5, inf, 1.0])
    for name, options in (
        ("maxls 0", {"maxls": 0}),
        ("maxls -1", {"maxls": -1}),
        ("maxls 1", {"maxls": 1}),
        ("maxcor 0", {"maxcor": 0}),
        ("maxcor 1", {"maxcor": 1}),
        ("maxcor 3", {"maxcor": 3}),
        ("ftol -1", {"ftol": -1.0}),
        ("ftol 0", {"ftol": 0.0}),
        ("ftol NaN", {"ftol": nan}),
        ("ftol 1e-3", {"ftol": 1e-3}),
        ("gtol -1", {"gtol": -1.0}),
        ("gtol NaN", {"gtol": nan}),
        ("gtol 0.1", {"gtol": 0.1}),
        ("eps 0", {"eps": 0.0}),
        ("eps -1e-8", {"eps": -1e-8}),
        ("eps 1e-3", {"eps": 1e-3}),
        ("eps NaN", {"eps": nan}),
        ("eps inf", {"eps": inf}),
    ):
        minimize.call(
            f"option {name}",
            "quadratic",
            start_vector,
            lower,
            upper,
            weights,
            centers,
            0.2,
            15000,
            15000,
            options,
        )
    for maxfun, maxiter in ((0, 15000), (1, 15000), (15000, 0), (15000, 2)):
        minimize.call(
            f"maxfun {maxfun}, maxiter {maxiter}",
            "quadratic",
            start_vector,
            lower,
            upper,
            weights,
            centers,
            0.2,
            maxfun,
            maxiter,
        )


def _script(
    x0: list[float],
    lower: list[float],
    upper: list[float],
    weights: list[float],
    centers: list[float],
    overrides: list[tuple[int, int, float]],
    maxcor: int = 10,
    evaluations: int = 200,
) -> dict[str, Any]:
    """Return the arguments of setulb_script with scipy's default tolerances."""
    return {
        "x0": np.array(x0),
        "lower": np.array(lower),
        "upper": np.array(upper),
        "maxcor": maxcor,
        "factr": 2.2204460492503131e-09 / np.finfo(float).eps,
        "pgtol": 1e-5,
        "maxls": 20,
        "weights": np.array(weights),
        "centers": np.array(centers),
        "overrides": np.array(overrides, dtype=float).reshape(len(overrides), 3),
        "evaluations": evaluations,
    }


def _finite_reset_script() -> dict[str, Any]:
    """Return a script that starts a line search with wrong input, with finite answers.

    Found by the review. The problem of the call "step that ends outside a bound" of
    minimize_lbfgsb (16 variables), its start clipped into the bounds, is
    answered with the function and its finite-difference gradient, as minimize does, until
    the point leaves a bound and the gradient raises. That point is answered with the
    function and a zero gradient, which minimize never does: the line search then starts
    with wrong input, and whether ``dcsrch`` keeps its state from before decides the next
    point. All answers are finite.
    """
    count = 4
    weights = np.repeat([0.72, 1.53, 2.65, 0.63], count)
    centers = np.repeat([4.92, 0.22, 5.0, -2.38], count)
    lower = np.repeat([-2.6, -0.02, -0.63, -2.12], count)
    upper = np.repeat([2.7, 0.66, 2.2, 2.36], count)
    x0 = np.clip(np.repeat([1.92, -0.93, -0.7, -1.93], count), lower, upper)
    fun = _test_function("quadratic", weights, centers, -0.96)
    ones = np.ones(len(x0)).tolist()
    zeros = np.zeros(len(x0)).tolist()
    overrides: list[tuple[int, int, float]] = []
    while True:
        evaluation = len(overrides) // (len(x0) + 1)
        arguments = _script(
            x0.tolist(),
            lower.tolist(),
            upper.tolist(),
            ones,
            zeros,
            overrides,
            evaluations=evaluation,
        )
        run = setulb_script(**arguments)
        point = run["points"][-1]
        if run["tasks"][-1][0] != 3:
            raise ValueError("the C code stopped before the point left its bounds")
        value = fun(point)
        try:
            derivative = approx_derivative(
                fun, point, method="2-point", abs_step=1e-8, f0=value, bounds=(lower, upper)
            )
            outside = False
        except ValueError:
            derivative = np.zeros(len(x0))
            outside = True
        overrides.append((evaluation, -1, value))
        overrides.extend((evaluation, i, float(derivative[i])) for i in range(len(x0)))
        if outside:
            return _script(
                x0.tolist(),
                lower.tolist(),
                upper.tolist(),
                ones,
                zeros,
                overrides,
                evaluations=evaluation + 1,
            )


def _float_of_bits(bits: int) -> float:
    """Return the double with the given bit pattern, signalling NaNs included."""
    return float(np.array([bits], dtype=np.uint64).view(np.float64)[0])


def _setulb_scripts() -> dict[str, dict[str, Any]]:
    """Return the scripted runs of the L-BFGS-B code: label and arguments of setulb_script.

    Besides a plain run, each script reaches one path of the C code that no fit and no call
    of ``minimize`` reaches (found by a search over random scripts against changed copies
    of the Rust port): a quiet NaN as the second argument of ``fmin``, a signalling NaN in
    ``fmax`` and ``fmin``, tied breakpoints in the heap of ``cauchy`` (insertion and
    rebuild), the clip of the subspace step to an upper bound in ``subsm``, each of the
    four projections of ``subsm`` at a bound that is a zero, and a line search that starts
    with wrong input, after which ``dcsrch`` keeps the state of the line search before:
    with finite answers at a point a rounding error outside a bound (which ``minimize``
    never answers, its gradient raises there), and with a signalling NaN bound.
    """
    inf = math.inf
    quiet_nan = math.nan
    signalling_nan = _float_of_bits(0x7FF4000000000001)
    return {
        "quadratic, true gradients": _script(
            [0.3, -2.0, 4.0],
            [-inf, -1.0, 0.0],
            [inf, 1.0, 3.0],
            [1.5, 0.7, 2.2],
            [0.1, 0.4, 3.5],
            [],
        ),
        "NaN gradient at an upper bound": _script(
            [-0.5], [-inf], [-0.5], [1.25], [-0.5], [(0, 0, quiet_nan), (1, -1, 5.0)], maxcor=3
        ),
        "signalling NaN lower bound": _script(
            [0.5], [signalling_nan], [inf], [1.75], [2.5], [], maxcor=3
        ),
        "tied breakpoints, insertion": _script(
            [-0.625, 3.5, 1.875, 0.0],
            [-inf, 1.25, 1.75, -inf],
            [0.5, inf, 2.0, 2.0],
            [2.75, 2.75, 0.75, 2.75],
            [-3.0, -1.0, -3.5, 4.0],
            [(3, 3, 0.0), (5, 1, 4.0)],
            maxcor=2,
        ),
        "tied breakpoints, rebuild": _script(
            [2.75, -0.75, -1.75, 5.25, 0.0, 0.5625, 1.0],
            [2.0, -inf, -inf, -inf, -1.0, 0.25, 1.0],
            [3.0, -0.75, 2.0, inf, inf, 1.5, 1.5],
            [0.25, 2.25, 3.0, 0.5, 2.25, 2.5, 3.0],
            [-1.0, -3.0, 2.0, -3.0, -3.5, -3.0, 1.5],
            [],
        ),
        "tied breakpoints, rebuild moving down": _script(
            [0.875, 0.75, -0.5, 1.0, -1.125, 2.25],
            [-0.5, 0.75, -inf, -1.5, -inf, 1.75],
            [inf, 1.0, -0.5, inf, 1.5, 2.25],
            [2.25, 2.75, 1.5, 2.75, 1.5, 1.25],
            [-2.5, 1.0, -4.0, -1.5, -1.5, -4.0],
            [(2, 4, 5.0)],
        ),
        "subspace step beyond an upper bound": _script(
            [1.5, -0.125], [1.5, -0.5], [inf, 1.0], [2.25, 0.5], [2.0, 3.5], [], maxcor=2
        ),
        # Found by the review: each of the four projections of subsm meets a bound that is
        # a negative zero with a step that ends on a positive zero (or the reverse), so the
        # order of the arguments of fmax and fmin decides the sign of the first coordinate.
        "subsm, lower bound -0.0": _script(
            [1.5, 0.25], [-0.0, -0.75], [inf, 2.25], [0.5, 2.25], [0.0, 2.25], [], maxcor=3
        ),
        "subsm, both bounds, lower -0.0": _script(
            [3.75, 1.75], [-0.0, -2.5], [4.0, 3.0], [1.0, 2.75], [0.0, 1.25], [], maxcor=3
        ),
        "subsm, both bounds, upper -0.0": _script(
            [-3.25, 4.0], [-4.0, -1.5], [-0.0, 1.5], [0.5, 3.0], [0.0, 0.5], [], maxcor=3
        ),
        "subsm, upper bound -0.0": _script(
            [-2.25, -0.75], [-inf, -1.5], [-0.0, inf], [0.25, 3.0], [0.0, -3.75], [], maxcor=3
        ),
        "line search reset, finite answers": _finite_reset_script(),
        "line search with wrong input": _script(
            [
                0.9457620761600205,
                0.6301244211331182,
                4.104676089345325,
                -2.020719217195833,
                1.6871111338203781,
                4.505861507356654,
            ],
            [-inf, -0.07030486891867627, 1.2743787863980844, -inf, -inf, signalling_nan],
            [
                inf,
                0.8323540599273249,
                inf,
                2.057655919903193,
                2.9256234204035554,
                4.505861507356654,
            ],
            [
                0.8608193955819053,
                0.5068647443034546,
                2.2014962324435334,
                0.24027057138233712,
                2.4807544721094517,
                3.079084238902146,
            ],
            [
                -0.33551566696748214,
                0.06224817116825232,
                -1.1669102859179947,
                0.9190127905482495,
                2.5748448433007356,
                -2.8510899029731087,
            ],
            [],
            maxcor=3,
        ),
    }


# --- cases: the reference ------------------------------------------------------------


def _histories() -> list[tuple[str, np.ndarray, int, int]]:
    """Return label, history, seasonal periods and steps of the fit sweeps."""
    rng = np.random.default_rng(SEED + 6)
    real = _real_prices()
    runs: list[tuple[str, np.ndarray, int, int]] = [
        ("akkudoktor test data, two days", real["akkudoktor"], 24, 24),
        ("energycharts test data, two days", real["energycharts"], 24, 48),
    ]
    # Hourly histories with daily seasons: lengths around the cycle counts, noise levels.
    for count, noise, hours in (
        (49, 0.05, 1),
        (60, 0.0, 24),
        (72, 0.2, 30),
        (100, 0.02, 48),
        (168, 0.001, 49),
        (240, 0.5, 24),
        (335, 0.05, 100),
    ):
        runs.append(
            (f"daily, {count} hours, noise {noise}", _prices(rng, count, 1, noise), 24, hours)
        )
    # Weekly seasons, hourly.
    for count, noise, hours in ((336, 0.05, 48), (337, 0.2, 24), (500, 0.01, 200), (840, 0.1, 48)):
        runs.append(
            (f"weekly, {count} hours, noise {noise}", _prices(rng, count, 1, noise), 168, hours)
        )
    # Quarter-hourly histories: daily and weekly seasons.
    for count, noise, hours in ((192, 0.05, 96), (400, 0.1, 192), (671, 0.02, 5)):
        runs.append(
            (
                f"daily, {count} quarter hours, noise {noise}",
                _prices(rng, count, 4, noise),
                96,
                hours,
            )
        )
    for count, noise, hours in ((1344, 0.05, 192), (2000, 0.2, 96)):
        runs.append(
            (
                f"weekly, {count} quarter hours, noise {noise}",
                _prices(rng, count, 4, noise),
                672,
                hours,
            )
        )
    # Shapes a caller produces: filled gaps (flat or linear parts), spikes, other signs.
    base = _prices(rng, 120, 1, 0.05)
    flat_start = base.copy()
    flat_start[:30] = base[30]
    flat_end = base.copy()
    flat_end[90:] = base[89]
    ramp = base.copy()
    ramp[40:70] = np.linspace(base[40], base[69], 30)
    spikes = base.copy()
    spikes[[7, 50, 51, 99]] = [-0.0005, 0.003, 0.0025, -0.0001]
    runs += [
        ("flat start (30 of 120 hours)", flat_start, 24, 24),
        ("flat end (30 of 120 hours)", flat_end, 24, 24),
        ("linear part (30 of 120 hours)", ramp, 24, 24),
        ("spikes and negative prices", spikes, 24, 24),
        ("negative prices only", -base, 24, 24),
        ("constant", np.full(100, 0.00009285), 24, 24),
        ("constant zero", np.zeros(60), 24, 12),
        ("constant but one value", np.where(np.arange(100) == 37, 0.0001, 0.00009285), 24, 24),
        (
            "constant with noise in the last bits",
            0.00009285 * (1.0 + 2.220446049250313e-16 * rng.integers(-3, 4, 100)),
            24,
            24,
        ),
        (
            "pure daily profile",
            _prices(rng, 96, 1, 0.0) / (1.0 + 0.1 * np.sin(np.arange(96) / 97.0)),
            24,
            24,
        ),
        ("prices in EUR/MWh", base * 1e6, 24, 24),
        ("very small prices", base * 1e-9, 24, 24),
        ("prices that overflow the objective", base * 1e200 * 1e4, 24, 24),
        ("rough values", _rough(rng, 90), 24, 24),
    ]
    # Other seasonal periods than the callers use, down to the simple initialization.
    for periods, count, hours in (
        (2, 4, 3),
        (2, 11, 5),
        (2, 12, 5),
        (3, 6, 4),
        (3, 31, 7),
        (5, 10, 11),
        (5, 14, 11),
        (7, 50, 15),
        (9, 18, 3),
        (12, 61, 30),
        (25, 77, 60),
    ):
        runs.append(
            (
                f"period {periods}, {count} values",
                0.0001 + 0.00003 * rng.standard_normal(count),
                periods,
                hours,
            )
        )
    # Found by the review: the fit stops at the default maxfun of 15000 (16224 evaluations).
    runs.append(
        (
            "weekly quarter hours, 1500 rough values",
            np.random.default_rng(1).standard_normal(1500),
            672,
            1,
        )
    )
    return runs


def _priceabc_cases() -> list[Case]:
    rng = np.random.default_rng(SEED + 7)
    cap = Case(
        "holtwinters/priceabc/cap_outliers",
        cap_outliers,
        "Clipping to mean +- sigma standard deviations: rough and price-like values of "
        "many lengths (the mean is a pairwise sum), constants, one value, NaN and infinity.",
    )
    for count in (1, 2, 7, 8, 9, 48, 100, 129, 336, 1000, 2000):
        cap.call(f"{count} rough values", _rough(rng, count), 2)
        cap.call(f"{count} prices", _prices(rng, count, 1, 0.3), 2)
    values = _rough(rng, 50)
    cap.call("sigma 1", values, 1)
    cap.call("sigma 0", values, 0)
    cap.call("constant", np.full(30, 0.1 + 0.2), 2)
    cap.call("zeros of both signs", np.array([0.0, -0.0, 0.0, -0.0]), 2)
    broken = values.copy()
    broken[3] = math.nan
    cap.call("a NaN", broken, 2)
    broken[3] = math.inf
    cap.call("an infinity", broken, 2)
    cap.call("values that overflow the variance", values * 1e200, 2)

    trace = Case(
        "holtwinters/priceabc/fit_trace",
        fit_trace,
        "The steps of _predict_ets on the real prices of the test data, on price-like "
        "series (hourly and quarter-hourly, daily and weekly seasons, noise levels, "
        "lengths around the cycle counts), on series with flat and linear parts as filled "
        "gaps give them, constants, extreme magnitudes and other seasonal periods. "
        "Returned are the initial level and seasonal values, the start vector of the "
        "minimizer (transformed parameters), the objective there, after each iteration "
        "and at the end, the result of the minimizer, the fitted parameters and the forecast.",
    )
    for label, history, periods, hours in _histories():
        trace.call(label, history, periods, hours)

    predict = Case(
        "holtwinters/priceabc/predict_ets",
        predict_ets,
        "_predict_ets itself: forecasts shorter and longer than a season, and what "
        "raises: too little history, a seasonal period below 2, no forecast steps, "
        "values that are not finite.",
    )
    real = _real_prices()["akkudoktor"]
    history = _prices(rng, 130, 1, 0.1)
    for hours in (1, 23, 24, 25, 48, 100):
        predict.call(f"real prices, {hours} steps", real, 24, hours)
    predict.call("130 hours, 60 steps", history, 24, 60)
    predict.call("47 values for a period of 24", history[:47], 24, 5)
    predict.call("no values", history[:0], 24, 5)
    predict.call("period 1", history, 1, 5)
    predict.call("period 0", history, 0, 5)
    predict.call("period -3", history, -3, 5)
    predict.call("no values and period 0", history[:0], 0, 5)
    predict.call("3 values and period 1", history[:3], 1, 5)
    predict.call("0 steps", history, 24, 0)
    predict.call("-1 steps", history, 24, -1)
    broken = history.copy()
    broken[77] = math.nan
    predict.call("a NaN", broken, 24, 5)
    broken[77] = -math.inf
    predict.call("an infinity", broken, 24, 5)
    predict.call("a NaN with the simple initialization", np.array([1.0, math.nan, 3.0, 4.0]), 2, 3)
    # Horizons that are not positive: statsmodels resolves `end = nobs + hours - 1` as a
    # location of the data; from -nobs on it is one (`end` before `start`, ValueError),
    # below it is none (KeyError).
    for count in (48, 49, 100):
        for hours in (-2 * count + 1, -2 * count):
            predict.call(f"{count} values, {hours} steps", history[:count], 24, hours)
    predict.call("48 values, the smallest int64 of steps", history[:48], 24, -(2**63))
    # Horizons numpy cannot allocate: the first array has 48 + hours + 1 values.
    largest = 2**63 - 1
    for label, hours in (
        ("the largest int64 of steps", largest),
        ("one value more than the largest dimension", largest - 48),
        ("the largest dimension", largest - 49),
        ("the smallest array that is too big", 2**60 - 49),
        ("an array of 8 EiB", 2**60 - 50),
        ("an array of 512 PiB", 2**56),
    ):
        predict.call(f"48 values, {label}", history[:48], 24, hours)
    # Python's unbounded ints in the checks and the messages.
    for periods in (2**62, 2**63 - 1, -(2**62) - 1, -(2**63)):
        predict.call(f"48 values, period {periods}", history[:48], periods, 5)
    # Found by the review: no limit on the horizon, and the history is checked first.
    predict.call("48 zeros, 673 steps", np.zeros(48), 24, 673)
    predict.call("47 zeros, 0 steps", np.zeros(47), 24, 0)
    # More than 10000 values: OpenBLAS sums the objective in threads unless it has one
    # (the recorder pins one, the port is the result of one thread).
    predict.call(
        "10001 values, period 168",
        np.random.default_rng(42).standard_normal(10001) * 0.0001,
        168,
        3,
    )
    return [cap, trace, predict]


def record() -> list[Case]:
    """Record the cases of the Holt-Winters fallback."""
    _check_libraries()
    return [
        *_blas_cases(),
        *_lapack_cases(),
        *_pandas_cases(),
        *_initialization_cases(),
        *_smoother_cases(),
        *_scipy_cases(),
        *_priceabc_cases(),
    ]
