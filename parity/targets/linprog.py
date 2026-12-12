"""Golden cases of the linear program solver behind the heat plan.

``akkudoktoreos.optimization.search.heatplan.plan_heat`` builds a linear program with
``scipy.sparse`` and solves it with ``scipy.optimize.linprog(method="highs")``. The Rust crate
``eos-linprog`` is that call and everything below it. The cases record

- ``csr_from_entries``: ``scipy.sparse.csr_matrix((value, (row, column)), shape=...)`` as
  ``heatplan._Rows.matrix`` calls it,
- ``highs_options``: the value of every HiGHS option after scipy passed its options,
- ``highs_input``: the arrays scipy hands to HiGHS for a program,
- ``solve_heatplan``, ``solve_other``: the result of ``linprog`` for the programs of the
  reference (captured from ``plan_heat`` while the search runs), for hand-made programs
  (infeasible, unbounded, degenerate, invalid arguments) and for random programs,
- ``solve_variants``: digests of the results of many variants of the captured programs.

The wrappers of this module take a program as arrays: the entries of both matrices in
coordinate form, as ``_Rows`` holds them. They build the matrices and call ``linprog`` with the
statements of ``plan_heat``.

A time limit that is hit makes the result depend on the speed of the machine. The cases use
limits far above the solve time, and limits of 0 and of 1 ns, whose outcome follows from where
HiGHS looks at its clock and not from the speed of the machine: a limit of 1 ns is over at the
first look, before presolve, unless the matrix has no entries (HiGHS then solves the program
without presolve and without looking); a limit of 0 skips that first look (HiGHS tests
``time_limit > 0`` there), so presolve runs until its own first look, unless it removes the
whole program before. Each of these outcomes was the same in 300 calls in each of three
processes.
"""

import importlib
import sys
import threading
import warnings
from dataclasses import dataclass, replace
from typing import Any, Optional

import numpy as np
import scipy.sparse as sparse
from scipy.optimize import linprog

from parity import reference
from parity.case import Case

# Private modules of scipy, which have no type stubs: the path from linprog to HiGHS.
highs_core: Any = importlib.import_module("scipy.optimize._highspy._core")
highs_options_module: Any = importlib.import_module("scipy.optimize._highspy._highs_options")
linprog_highs: Any = importlib.import_module("scipy.optimize._linprog_highs")
linprog_util: Any = importlib.import_module("scipy.optimize._linprog_util")

SEED = 20261212

# splitmix64, the generator of the sweeps (the Rust test repeats it).
_GAMMA = 0x9E3779B97F4A7C15
_MIX_1 = 0xBF58476D1CE4E5B9
_MIX_2 = 0x94D049BB133111EB
# FNV-1a on 64 bit words, the digest of the sweeps.
_FNV_OFFSET = 0xCBF29CE484222325
_FNV_PRIME = 0x100000001B3
_MASK = (1 << 64) - 1

# Parts of a program a sweep changes (bits of ``parts``).
COST, MATRIX, SIDES, BOUNDS = 1, 2, 4, 8

# A program as the positional arguments of the wrappers: cost, the entries, shape and
# right-hand side of the rows with slack, the same of the equalities, the bounds.
_Arguments = tuple[
    np.ndarray,
    np.ndarray,
    np.ndarray,
    np.ndarray,
    tuple[int, int],
    np.ndarray,
    np.ndarray,
    np.ndarray,
    np.ndarray,
    tuple[int, int],
    np.ndarray,
    np.ndarray,
]


@dataclass(frozen=True)
class Program:
    """A linear program as the wrappers take it.

    Attributes:
        c: Objective coefficients.
        ub_value: Values of the entries of the inequality matrix.
        ub_row: Rows of the entries of the inequality matrix.
        ub_column: Columns of the entries of the inequality matrix.
        ub_shape: ``(rows, columns)`` of the inequality matrix.
        b_ub: Right hand sides of the inequality rows.
        eq_value: Values of the entries of the equality matrix.
        eq_row: Rows of the entries of the equality matrix.
        eq_column: Columns of the entries of the equality matrix.
        eq_shape: ``(rows, columns)`` of the equality matrix.
        b_eq: Right hand sides of the equality rows.
        bounds: ``(variables, 2)`` lower and upper bound of every variable.
    """

    c: np.ndarray
    ub_value: np.ndarray
    ub_row: np.ndarray
    ub_column: np.ndarray
    ub_shape: tuple[int, int]
    b_ub: np.ndarray
    eq_value: np.ndarray
    eq_row: np.ndarray
    eq_column: np.ndarray
    eq_shape: tuple[int, int]
    b_eq: np.ndarray
    bounds: np.ndarray

    def arguments(self) -> _Arguments:
        """Return the program as the positional arguments of the wrappers."""
        return (
            self.c,
            self.ub_value,
            self.ub_row,
            self.ub_column,
            self.ub_shape,
            self.b_ub,
            self.eq_value,
            self.eq_row,
            self.eq_column,
            self.eq_shape,
            self.b_eq,
            self.bounds,
        )


def _floats(values: Any) -> np.ndarray:
    return np.array(values, dtype=np.float64)


def _ints(values: Any) -> np.ndarray:
    return np.array(values, dtype=np.int64)


def make_program(
    c: Any,
    ub: list[tuple[list[tuple[int, float]], float]],
    eq: list[tuple[list[tuple[int, float]], float]],
    bounds: Any,
) -> Program:
    """Return a program from rows ``(entries, right hand side)``, as ``_Rows.add`` takes them."""
    parts = []
    for rows in (ub, eq):
        value = [v for entries, _ in rows for _, v in entries]
        row = [index for index, (entries, _) in enumerate(rows) for _ in entries]
        column = [k for entries, _ in rows for k, _ in entries]
        parts.append((_floats(value), _ints(row), _ints(column), _floats([r for _, r in rows])))
    count = len(c)
    return Program(
        _floats(c),
        parts[0][0],
        parts[0][1],
        parts[0][2],
        (len(ub), count),
        parts[0][3],
        parts[1][0],
        parts[1][1],
        parts[1][2],
        (len(eq), count),
        parts[1][3],
        _floats(bounds).reshape(-1, 2),
    )


# --------------------------------------------------------------------------- wrappers


def csr_from_entries(
    value: np.ndarray, row: np.ndarray, column: np.ndarray, rows: int, columns: int
) -> dict[str, Any]:
    """Return the arrays of ``csr_matrix((value, (row, column)), shape=(rows, columns))``."""
    matrix = sparse.csr_matrix((value, (row, column)), shape=(rows, columns))
    return {
        "indptr": matrix.indptr.astype(np.int64),
        "indices": matrix.indices.astype(np.int64),
        "data": matrix.data,
    }


def _call_linprog(
    c: np.ndarray,
    ub_value: np.ndarray,
    ub_row: np.ndarray,
    ub_column: np.ndarray,
    ub_shape: tuple[int, int],
    b_ub: np.ndarray,
    eq_value: np.ndarray,
    eq_row: np.ndarray,
    eq_column: np.ndarray,
    eq_shape: tuple[int, int],
    b_eq: np.ndarray,
    bounds: np.ndarray,
    time_limit: Optional[float],
) -> Any:
    """Build the matrices as ``_Rows.matrix`` and call ``linprog`` as ``plan_heat`` does."""
    matrix_ub = sparse.csr_matrix((ub_value, (ub_row, ub_column)), shape=(ub_shape[0], ub_shape[1]))
    matrix_eq = sparse.csr_matrix((eq_value, (eq_row, eq_column)), shape=(eq_shape[0], eq_shape[1]))
    options = {} if time_limit is None else {"time_limit": time_limit}
    return linprog(  # type: ignore[call-overload]  # sparse matrices are valid
        c,
        A_ub=matrix_ub,
        b_ub=b_ub,
        A_eq=matrix_eq,
        b_eq=b_eq,
        bounds=bounds,
        method="highs",
        options=options,
    )


def _sensitivity(part: Any) -> dict[str, Any]:
    return {"residual": part.residual, "marginals": part.marginals}


def solve(
    c: np.ndarray,
    ub_value: np.ndarray,
    ub_row: np.ndarray,
    ub_column: np.ndarray,
    ub_shape: tuple[int, int],
    b_ub: np.ndarray,
    eq_value: np.ndarray,
    eq_row: np.ndarray,
    eq_column: np.ndarray,
    eq_shape: tuple[int, int],
    b_eq: np.ndarray,
    bounds: np.ndarray,
    time_limit: Optional[float],
) -> dict[str, Any]:
    """Return the fields of the result of ``linprog`` and the warnings of the call."""
    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter("always")
        result = _call_linprog(
            c,
            ub_value,
            ub_row,
            ub_column,
            ub_shape,
            b_ub,
            eq_value,
            eq_row,
            eq_column,
            eq_shape,
            b_eq,
            bounds,
            time_limit,
        )
    return {
        "x": result.x,
        "fun": result.fun,
        "slack": result.slack,
        "con": result.con,
        "status": int(result.status),
        "success": bool(result.success),
        "message": result.message,
        "nit": int(result.nit),
        "crossover_nit": result.crossover_nit,
        "ineqlin": _sensitivity(result.ineqlin),
        "eqlin": _sensitivity(result.eqlin),
        "lower": _sensitivity(result.lower),
        "upper": _sensitivity(result.upper),
        "warnings": [f"{item.category.__name__}: {item.message}" for item in caught],
    }


def highs_input(
    c: np.ndarray,
    ub_value: np.ndarray,
    ub_row: np.ndarray,
    ub_column: np.ndarray,
    ub_shape: tuple[int, int],
    b_ub: np.ndarray,
    eq_value: np.ndarray,
    eq_row: np.ndarray,
    eq_column: np.ndarray,
    eq_shape: tuple[int, int],
    b_eq: np.ndarray,
    bounds: np.ndarray,
) -> dict[str, Any]:
    """Return the arrays ``_linprog_highs`` passes to ``_highs_wrapper`` for a program."""
    seen: dict[str, Any] = {}
    real = linprog_highs._highs_wrapper

    def spy(
        cost: Any,
        indptr: Any,
        indices: Any,
        data: Any,
        lhs: Any,
        rhs: Any,
        lb: Any,
        ub: Any,
        integrality: Any,
        options: Any,
    ) -> Any:
        seen.update(
            c=cost.copy(),
            indptr=indptr.astype(np.int64),
            indices=indices.astype(np.int64),
            index_type=str(indices.dtype),
            data=data.copy(),
            lhs=lhs.copy(),
            rhs=rhs.copy(),
            lb=lb.copy(),
            ub=ub.copy(),
            integrality=int(integrality.size),
        )
        return real(cost, indptr, indices, data, lhs, rhs, lb, ub, integrality, options)

    linprog_highs._highs_wrapper = spy
    try:
        _call_linprog(
            c,
            ub_value,
            ub_row,
            ub_column,
            ub_shape,
            b_ub,
            eq_value,
            eq_row,
            eq_column,
            eq_shape,
            b_eq,
            bounds,
            None,
        )
    finally:
        linprog_highs._highs_wrapper = real
    return seen


def _bits(value: float) -> str:
    return np.float64(value).tobytes()[::-1].hex()


def highs_options(time_limit: Optional[float]) -> dict[str, Any]:
    """Return the HiGHS options of a ``linprog`` call and the warnings of the call.

    The options are read from the ``Highs`` object of the call after the solve, one
    ``name=value`` per line in the order of HiGHS: bools as ``true`` and ``false``, floats as
    the 16 hex digits of their bits.
    """
    created = []
    real = highs_core._Highs

    def create() -> Any:
        created.append(real())
        return created[-1]

    program = make_program([1.0], [([(0, -1.0)], -1.0)], [], [[0.0, np.inf]])
    highs_core._Highs = create
    try:
        with warnings.catch_warnings(record=True) as caught:
            warnings.simplefilter("always")
            _call_linprog(*program.arguments(), time_limit=time_limit)
    finally:
        highs_core._Highs = real
    (highs,) = created
    lines = []
    for name in highs_options_module.HighsOptionsManager().get_highs_options_records():
        _, value = highs.getOptionValue(name)
        if isinstance(value, bool):
            text = "true" if value else "false"
        elif isinstance(value, float):
            text = _bits(value)
        else:
            text = str(value)
        lines.append(f"{name}={text}\n")
    return {
        "options": "".join(lines),
        "warnings": [f"{item.category.__name__}: {item.message}" for item in caught],
    }


def status_message(code: int, message: str) -> list[Any]:
    """Return scipy's status and message for a model status of HiGHS given as a number."""
    members = {int(member): member for member in highs_core.HighsModelStatus.__members__.values()}
    status, text = linprog_highs._highs_to_scipy_status_message(members.get(code, code), message)
    return [status, text]


def check_result(
    x: Optional[np.ndarray],
    fun: float,
    status: int,
    slack: np.ndarray,
    con: np.ndarray,
    bounds: np.ndarray,
    message: str,
) -> list[Any]:
    """Return status and message of ``_check_result`` with the tolerance ``linprog`` passes."""
    status, message = linprog_util._check_result(
        x, fun, status, slack, con, bounds, 1e-9, message, None
    )
    return [int(status), message]


def highs_version() -> str:
    """Return ``major.minor.patch githash`` of the HiGHS inside scipy."""
    highs = highs_core._Highs()
    return f"{highs.version()} {highs.githash()}"


# --------------------------------------------------------------------------- sweeps


def uniform(seed: int, count: int) -> np.ndarray:
    """Return ``count`` numbers in [0, 1) from splitmix64 with the state ``seed``."""
    with np.errstate(over="ignore"):
        z = np.uint64(seed & _MASK) + np.uint64(_GAMMA) * np.arange(1, count + 1, dtype=np.uint64)
        z = (z ^ (z >> np.uint64(30))) * np.uint64(_MIX_1)
        z = (z ^ (z >> np.uint64(27))) * np.uint64(_MIX_2)
        z = z ^ (z >> np.uint64(31))
    return (z >> np.uint64(11)).astype(np.float64) * 2.0**-53


def digest(arrays: list[np.ndarray]) -> int:
    """Return the FNV-1a digest of the bit patterns of float arrays, as a signed 64 bit int."""
    value = _FNV_OFFSET
    for array in arrays:
        words = np.ascontiguousarray(array, dtype=np.float64).reshape(-1).view(np.uint64)
        for word in words.tolist():
            value = ((value ^ word) * _FNV_PRIME) & _MASK
    return value - (1 << 64) if value >= 1 << 63 else value


def variant(program: Program, seed: int, amplitude: float, parts: int, levels: int) -> Program:
    """Return a program with every value of the chosen parts scaled by a random factor.

    The factor of a value is ``1 + amplitude * (2 u - 1)`` with ``u`` from ``uniform``; with
    ``levels > 0`` ``u`` is rounded down to a multiple of ``1 / levels``, which keeps ties.
    The stream covers all values of the program in the order c, inequality matrix, b_ub,
    equality matrix, b_eq, bounds (row by row), whatever ``parts`` selects.
    """
    arrays = [
        program.c,
        program.ub_value,
        program.b_ub,
        program.eq_value,
        program.b_eq,
        program.bounds.reshape(-1),
    ]
    selected = [COST, MATRIX, SIDES, MATRIX, SIDES, BOUNDS]
    u = uniform(seed, sum(array.size for array in arrays))
    if levels > 0:
        u = np.floor(u * float(levels)) / float(levels)
    factor = 1.0 + amplitude * (2.0 * u - 1.0)
    changed = []
    start = 0
    for array, part in zip(arrays, selected, strict=True):
        piece = factor[start : start + array.size]
        start += array.size
        changed.append(array * piece if parts & part else array)
    return replace(
        program,
        c=changed[0],
        ub_value=changed[1],
        b_ub=changed[2],
        eq_value=changed[3],
        b_eq=changed[4],
        bounds=changed[5].reshape(-1, 2),
    )


def solve_variants(
    c: np.ndarray,
    ub_value: np.ndarray,
    ub_row: np.ndarray,
    ub_column: np.ndarray,
    ub_shape: tuple[int, int],
    b_ub: np.ndarray,
    eq_value: np.ndarray,
    eq_row: np.ndarray,
    eq_column: np.ndarray,
    eq_shape: tuple[int, int],
    b_eq: np.ndarray,
    bounds: np.ndarray,
    seed: int,
    count: int,
    amplitude: float,
    parts: int,
    levels: int,
) -> dict[str, Any]:
    """Solve ``count`` variants of a program and return digests of their results.

    Variant ``k`` is ``variant(program, seed + k, amplitude, parts, levels)``.

    Returns:
        Per variant: ``input`` (digest of the changed program), ``status``, ``nit``, ``fun``
        (NaN without solution), ``x`` (digest of the solution, 0 without), ``all`` (digest
        of x, slack, con and the four marginals, 0 without solution), ``success``,
        ``message``, ``crossover_nit`` (None if HiGHS reported an error) and ``residuals``
        (digest of the residuals of ``ineqlin``, ``eqlin``, ``lower`` and ``upper``, 0
        without solution).
    """
    program = Program(
        c,
        ub_value,
        ub_row,
        ub_column,
        tuple(ub_shape),  # type: ignore[arg-type]
        b_ub,
        eq_value,
        eq_row,
        eq_column,
        tuple(eq_shape),  # type: ignore[arg-type]
        b_eq,
        bounds,
    )
    names = ("input", "status", "nit", "x", "all", "residuals")
    found: dict[str, list[int]] = {name: [] for name in names}
    fun = []
    success: list[bool] = []
    message: list[str] = []
    crossover_nit: list[Optional[int]] = []
    for index in range(count):
        changed = variant(program, seed + index, amplitude, parts, levels)
        found["input"].append(
            digest(
                [
                    changed.c,
                    changed.ub_value,
                    changed.b_ub,
                    changed.eq_value,
                    changed.b_eq,
                    changed.bounds,
                ]
            )
        )
        result = _call_linprog(*changed.arguments(), time_limit=None)
        found["status"].append(int(result.status))
        found["nit"].append(int(result.nit))
        success.append(bool(result.success))
        message.append(result.message)
        crossover_nit.append(None if result.crossover_nit is None else int(result.crossover_nit))
        if result.x is None:
            fun.append(np.nan)
            found["x"].append(0)
            found["all"].append(0)
            found["residuals"].append(0)
            continue
        fun.append(result.fun)
        found["x"].append(digest([result.x]))
        found["all"].append(
            digest(
                [
                    result.x,
                    result.slack,
                    result.con,
                    result.ineqlin.marginals,
                    result.eqlin.marginals,
                    result.lower.marginals,
                    result.upper.marginals,
                ]
            )
        )
        found["residuals"].append(
            digest(
                [
                    result.ineqlin.residual,
                    result.eqlin.residual,
                    result.lower.residual,
                    result.upper.residual,
                ]
            )
        )
    return {
        **{name: _ints(found[name]) for name in names},
        "fun": _floats(fun),
        "success": success,
        "message": message,
        "crossover_nit": crossover_nit,
    }


# --------------------------------------------------------------------------- programs of the reference


@dataclass(frozen=True)
class Captured:
    """A ``linprog`` call of ``plan_heat``: the program and what scipy returned."""

    program: Program
    status: int
    x: Optional[np.ndarray]

    def key(self) -> bytes:
        """Return the bytes that order and tell apart the captured programs."""
        return b"".join(
            np.ascontiguousarray(part).tobytes()
            for part in self.program.arguments()
            if isinstance(part, np.ndarray)
        )


def capture(run: Any) -> list[Captured]:
    """Return the programs ``plan_heat`` solves while ``run()`` runs, without duplicates.

    The starts of a search run in threads, so the order of the calls is not fixed: the programs
    are returned in the order of their bytes.
    """
    # Any: the module is patched, which its types do not allow.
    heatplan: Any = importlib.import_module("akkudoktoreos.optimization.search.heatplan")

    captured: list[Captured] = []
    lock = threading.Lock()
    real_matrix = heatplan._Rows.matrix
    real_linprog = heatplan.linprog

    def matrix(rows: Any, columns: int) -> Any:
        built: Any = real_matrix(rows, columns)
        built.eos_rows = (
            _floats(rows.value),
            _ints(rows.row),
            _ints(rows.column),
            (len(rows.rhs), columns),
        )
        return built

    def spy(c: Any, **kwargs: Any) -> Any:
        result = real_linprog(c, **kwargs)
        ub, eq = kwargs["A_ub"].eos_rows, kwargs["A_eq"].eos_rows
        program = Program(
            _floats(c),
            ub[0],
            ub[1],
            ub[2],
            ub[3],
            _floats(kwargs["b_ub"]),
            eq[0],
            eq[1],
            eq[2],
            eq[3],
            _floats(kwargs["b_eq"]),
            _floats(kwargs["bounds"]),
        )
        with lock:
            captured.append(
                Captured(program, int(result.status), None if result.x is None else result.x.copy())
            )
        return result

    heatplan._Rows.matrix = matrix
    heatplan.linprog = spy
    try:
        run()
    finally:
        heatplan._Rows.matrix = real_matrix
        heatplan.linprog = real_linprog
    unique = {item.key(): item for item in captured}
    return [unique[key] for key in sorted(unique)]


def _house(
    scenarios: Any,
    rng: np.random.Generator,
    slots: int,
    *,
    kind: str = "direct",
    slot_seconds: float = 900.0,
    first_slot_fraction: float = 1.0,
    outdoor_mean_c: float = -3.0,
    start_c: float = 21.0,
    setback: bool = False,
    limit_w: Optional[float] = None,
    weighted: bool = False,
    blocked: Optional[tuple[int, int]] = None,
    running: bool = False,
    negative_prices: bool = False,
    protection: bool = True,
) -> list[Captured]:
    """Return the program of the heat plan of a house with only a heat pump, from the idle plan.

    The house is the one of ``tests/test_thermalsearch.py:small_house`` and
    ``scripts/heatplan_stress.py`` with a random outdoor temperature, random prices and
    random comfort bands.
    """
    from akkudoktoreos.devices.models.inverter import InverterParams
    from akkudoktoreos.optimization.kernel import Plan, PlanningProblem, simulate
    from akkudoktoreos.optimization.objective import Objective, ObjectiveSettings
    from akkudoktoreos.optimization.search import SearchSettings
    from akkudoktoreos.optimization.search.moves import MoveContext
    from akkudoktoreos.thermal.planninginput import build_thermal_device
    from akkudoktoreos.thermal.thermaldistribution import DirectDistributionSettings
    from akkudoktoreos.thermal.thermalmodels import ThermalComfortBand

    direct = kind == "direct"
    hours = slot_seconds / 3600.0
    outdoor = outdoor_mean_c + 4.0 * np.sin(np.arange(slots) * hours * 2.0 * np.pi / 24.0)
    outdoor = outdoor + rng.normal(0.0, 0.7, slots)
    price = rng.uniform(1.5e-4, 6e-4, slots)
    if negative_prices:
        price[slots // 3 : slots // 2] = -rng.uniform(1e-5, 2e-4, slots // 2 - slots // 3)
    bands = []
    for slot in range(slots):
        low = 20.0 + float(rng.uniform(-0.5, 1.0))
        if setback and (slot // max(slots // 4, 1)) % 2 == 1:
            low -= 3.0
        bands.append(
            ThermalComfortBand(
                min_temperature_c=low,
                target_temperature_c=low + 1.0,
                max_temperature_c=low + 3.0 + float(rng.uniform(0.0, 1.0)),
            )
        )
    block = None
    if blocked is not None:
        block = np.zeros(slots, dtype=bool)
        block[blocked[0] : blocked[1]] = True
    unit = build_thermal_device(
        scenarios.HEAT_BUILDING,
        DirectDistributionSettings() if direct else scenarios.HEAT_AIR,
        scenarios.HEAT_PROFILE,
        outdoor_c=outdoor,
        comfort_bands=bands,
        initial_temperature_c=[start_c] * (2 if direct else 3),
        delivery_temperature_c=20.0,
        slot_seconds=slot_seconds,
        first_slot_fraction=first_slot_fraction,
        electrical=scenarios.HEAT_ELECTRICAL,
        initial_running=running,
        blocked=block,
        protection_min_c=16.0 if protection else None,
        reference_room_c=bands[-1].target_temperature_c,
        max_electric_power_w=limit_w,
        under_weight=rng.uniform(0.2, 1.0, (slots, 3)) if weighted else None,
    )
    load_wh = rng.uniform(40.0, 400.0, slots) * hours
    load_wh[0] *= first_slot_fraction
    problem = PlanningProblem(
        slot_duration_h=hours,
        pv_wh=np.zeros(slots),
        load_wh=load_wh,
        import_price_per_wh=price,
        feed_in_tariff_per_wh=np.zeros(slots),
        inverters=(InverterParams(max_power_w=8000.0, battery_index=None),),
        thermal=(unit,),
        first_slot_fraction=first_slot_fraction,
    )
    objective = Objective(problem, ObjectiveSettings())
    context = MoveContext(problem, objective, SearchSettings())
    plan = Plan.idle(problem)
    return capture(lambda: context.plan_thermal(plan, simulate(problem, plan), 0))


def houses(scenarios: Any) -> list[tuple[str, Captured]]:
    """Return the labelled programs of the houses with only a heat pump."""
    rng = np.random.default_rng(SEED)
    settings: list[tuple[str, int, dict[str, Any]]] = [
        ("cold house, 24 slots of 15 min", 24, {}),
        ("air distribution (3 states), 24 slots", 24, {"kind": "air"}),
        (
            "slots of 30 min, shortened first slot",
            24,
            {"slot_seconds": 1800.0, "first_slot_fraction": 0.4},
        ),
        ("slots of 60 min, night setback", 24, {"slot_seconds": 3600.0, "setback": True}),
        (
            "electric limit of 1500 W",
            24,
            {"limit_w": 1500.0, "outdoor_mean_c": -8.0, "start_c": 19.5},
        ),
        ("tight electric limit of 600 W, 12 slots", 12, {"limit_w": 600.0}),
        ("weighted shortfall (three tiers), cold start", 24, {"weighted": True, "start_c": 17.0}),
        ("blocked period, running before", 24, {"blocked": (6, 14), "running": True}),
        ("negative prices, mild weather", 24, {"negative_prices": True, "outdoor_mean_c": 9.0}),
        (
            "no protection minimum, room far below the band",
            16,
            {"protection": False, "start_c": 12.0},
        ),
        ("mild weather, room above the band", 16, {"outdoor_mean_c": 12.0, "start_c": 27.0}),
        (
            "air distribution, electric limit, tiers, 48 slots",
            48,
            {"kind": "air", "limit_w": 2500.0, "weighted": True, "setback": True},
        ),
        ("stress house, 48 slots", 48, {"setback": True}),
        ("one slot", 1, {}),
        ("two slots, air distribution", 2, {"kind": "air"}),
    ]
    labelled = []
    for label, slots, options in settings:
        (found,) = _house(scenarios, rng, slots, **options)
        labelled.append((label, found))
    return labelled


def searches(scenarios: Any) -> list[tuple[str, Captured]]:
    """Return labelled programs of whole searches of plants with batteries and vehicles.

    Of every search the first, the middle and the last program in the order of their bytes are
    kept.
    """
    from akkudoktoreos.optimization.search import DeviceSearch, SearchSettings

    labelled = []
    for name, plant, slots in (
        ("winter_clear", "C", 48),
        ("price_spike", "D", 48),
        ("shoulder_mixed", "C", 96),
    ):
        problem, objective = scenarios.build(scenarios.make_series(name), plant, slots=slots)
        search = DeviceSearch(problem, objective, settings=SearchSettings(max_passes=3))
        found = capture(search.solve)
        picks = sorted({0, len(found) // 2, len(found) - 1})
        for pick in picks:
            labelled.append(
                (
                    f"search {name}, plant {plant}, {slots} slots: program {pick} of {len(found)}",
                    found[pick],
                )
            )
    return labelled


# --------------------------------------------------------------------------- hand-made programs


def _random_program(
    rng: np.random.Generator, variables: int, rows: int, equalities: int
) -> Program:
    """Return a random sparse program with a slack per inequality row (always feasible)."""
    ub = []
    for row in range(rows):
        columns = rng.choice(variables, size=int(rng.integers(1, 5)), replace=False)
        entries = [(int(column), float(rng.normal())) for column in columns]
        entries.append((variables + row, -1.0))
        ub.append((entries, float(rng.normal())))
    eq = []
    for _ in range(equalities):
        columns = rng.choice(variables, size=int(rng.integers(2, 4)), replace=False)
        eq.append(([(int(column), float(rng.normal())) for column in columns], float(rng.normal())))
    cost = np.concatenate([rng.normal(size=variables), rng.uniform(0.5, 5.0, rows)])
    bounds = np.column_stack(
        [
            np.concatenate([rng.uniform(-10.0, -1.0, variables), np.zeros(rows)]),
            np.concatenate([rng.uniform(1.0, 10.0, variables), np.full(rows, np.inf)]),
        ]
    )
    return make_program(cost, ub, eq, bounds)


def hand_made() -> list[tuple[str, Program, Optional[float]]]:
    """Return labelled programs that reach the branches of ``linprog`` the heat plan cannot."""
    inf = np.inf
    two = [[0.0, inf], [0.0, inf]]
    simple = make_program(
        [-1.0, -2.0], [([(0, 1.0), (1, 1.0)], 4.0), ([(0, 1.0), (1, 3.0)], 6.0)], [], two
    )
    no_entries = make_program([1.0], [], [], [[0.0, inf]])
    presolved = make_program([1.0], [([(0, -1.0)], -1.0)], [], [[0.0, inf]])
    cases: list[tuple[str, Program, Optional[float]]] = [
        ("two variables, optimum at a vertex", simple, None),
        ("time limit of 60 s", simple, 60.0),
        ("infinite time limit", simple, inf),
        ("NaN time limit", simple, np.nan),
        ("negative time limit: warning, not set", simple, -1.0),
        (
            "infeasible: x <= 1 and x >= 2",
            make_program([1.0], [([(0, 1.0)], 1.0), ([(0, -1.0)], -2.0)], [], [[0.0, inf]]),
            None,
        ),
        (
            "infeasible equalities",
            make_program(
                [0.3, 0.7],
                [],
                [([(0, 1.0), (1, 1.0)], 1.0), ([(0, 1.0), (1, 1.0)], 2.0)],
                two,
            ),
            None,
        ),
        (
            "unbounded: minimise -x without upper bound",
            make_program([-1.0, 0.5], [([(0, -1.0), (1, 1.0)], 3.0)], [], two),
            None,
        ),
        (
            "unbounded free variable",
            make_program([1.0], [([(0, 1.0)], 5.0)], [], [[-inf, inf]]),
            None,
        ),
        (
            "lower bound above upper bound",
            make_program([1.0, 1.0], [([(0, 1.0), (1, 1.0)], 4.0)], [], [[2.0, 1.0], [0.0, inf]]),
            None,
        ),
        (
            "NaN bounds mean no bound",
            make_program(
                [1.0, -1.0],
                [([(0, -1.0)], 3.0), ([(1, 1.0)], 7.5)],
                [],
                [[np.nan, 4.0], [0.0, np.nan]],
            ),
            None,
        ),
        (
            "one pair of bounds for all variables",
            make_program(
                [1.0, 2.0, -3.0], [([(0, 1.0), (1, 1.0), (2, 1.0)], 2.5)], [], [[-1.25, 1.5]]
            ),
            None,
        ),
        (
            "fixed and free variables, equality rows only",
            make_program(
                [0.1, -0.2, 0.3],
                [],
                [([(0, 1.0), (1, 2.0), (2, -1.0)], 0.7), ([(1, 1.0), (2, 1.0)], 1.9)],
                [[0.3, 0.3], [-inf, inf], [-inf, inf]],
            ),
            None,
        ),
        (
            "degenerate: zero cost, many optima",
            make_program(
                [0.0, 0.0, 0.0],
                [([(0, 1.0), (1, 1.0), (2, 1.0)], 3.0), ([(0, -1.0), (1, -1.0)], -1.0)],
                [([(0, 1.0), (2, -1.0)], 0.0)],
                [[0.0, 2.0]] * 3,
            ),
            None,
        ),
        (
            "degenerate: equal costs, repeated rows, a redundant equality",
            make_program(
                [1.0, 1.0, 1.0, 1.0],
                [([(k, -1.0) for k in range(4)], -2.0)] * 3
                + [([(0, 1.0), (1, 1.0)], 1.5), ([(2, 1.0), (3, 1.0)], 1.5)],
                [([(0, 1.0), (1, -1.0)], 0.0), ([(0, 2.0), (1, -2.0)], 0.0)],
                [[0.0, 1.0]] * 4,
            ),
            None,
        ),
        (
            "stored zeros, values below 1e-9 and a negative zero cost",
            make_program(
                [-0.0, 1.0, 2.0],
                [
                    ([(0, 1.0), (1, 0.0), (2, 1e-12)], 4.0),
                    ([(0, -0.0), (1, -1.0), (2, -1.0)], -1.0),
                ],
                [([(0, 1.0), (1, 5e-10), (2, 1.0)], 2.0)],
                [[0.0, 3.0]] * 3,
            ),
            None,
        ),
        (
            "an entry twice in a row is added, the columns are not sorted",
            make_program(
                [1.0, -1.0, 0.5],
                [([(2, 1.0), (0, 0.25), (2, 0.5), (1, 1.0), (0, 0.125)], 3.0)],
                [([(1, 1.0), (0, -1.0)], 0.5)],
                [[0.0, 10.0]] * 3,
            ),
            None,
        ),
        (
            "no inequality rows",
            make_program([1.0, 2.0], [], [([(0, 1.0), (1, 1.0)], 1.0)], two),
            None,
        ),
        (
            "no rows at all",
            make_program([1.0, -2.0], [], [], [[0.0, 3.0], [-1.0, 4.0]]),
            None,
        ),
        # Subnormal numbers: a binary linked with -ffast-math flushes them to zero in HiGHS
        # (x stays, fun and the marginal become 0).
        (
            "subnormal lower bound: x and fun are 1e-310",
            make_program([1.0], [], [], [[1e-310, 1.0]]),
            None,
        ),
        (
            "subnormal cost, x fixed at 1: fun and the lower marginal are 1e-310",
            make_program([1e-310], [], [], [[1.0, 1.0]]),
            None,
        ),
        (
            "empty columns and an empty row",
            make_program(
                [1.0, 0.0, -1.0, 2.0],
                [([(0, 1.0), (2, 1.0)], 2.0), ([], 1.0)],
                [],
                [[0.0, 5.0]] * 4,
            ),
            None,
        ),
        (
            "an empty row that cannot hold",
            make_program([1.0, 1.0], [([], -1.0), ([(0, 1.0)], 2.0)], [], two),
            None,
        ),
        (
            "a matrix value of 1e15, which HiGHS rejects: model error",
            make_program(
                [1e12, 1e-12],
                [([(0, 1e15), (1, 1e-3)], 1e15)],
                [([(0, 1.0), (1, 1e9)], 1e9)],
                two,
            ),
            None,
        ),
        # A limit of 0 or of 1 ns: the outcome follows from where HiGHS looks at its clock
        # (see the docstring of the module), not from the speed of the machine.
        ("time limit of 0: reached before the solve", simple, 0.0),
        ("time limit of 1 ns: reached", simple, 1e-9),
        ("time limit of 0, matrix without entries: solved", no_entries, 0.0),
        ("time limit of 1 ns, matrix without entries: solved", no_entries, 1e-9),
        ("time limit of 0, presolve removes the whole program: solved", presolved, 0.0),
        ("time limit of 1 ns, presolve would remove the whole program: reached", presolved, 1e-9),
    ]
    # Arguments linprog rejects.
    broken: list[tuple[str, dict[str, Any]]] = [
        (
            "ValueError: no variables",
            {
                "c": _floats([]),
                "ub_shape": (2, 0),
                "ub_value": _floats([]),
                "ub_row": _ints([]),
                "ub_column": _ints([]),
                "bounds": _floats([]).reshape(0, 2),
            },
        ),
        ("ValueError: infinite cost", {"c": _floats([inf, 1.0])}),
        ("ValueError: NaN cost", {"c": _floats([1.0, np.nan])}),
        ("ValueError: A_ub with other columns than c", {"ub_shape": (2, 3)}),
        ("ValueError: NaN in A_ub", {"ub_value": _floats([1.0, np.nan, 1.0, 3.0])}),
        ("ValueError: b_ub with other rows than A_ub", {"b_ub": _floats([4.0, 6.0, 1.0])}),
        ("ValueError: infinite b_ub", {"b_ub": _floats([4.0, inf])}),
        ("ValueError: A_eq with other columns than c", {"eq_shape": (0, 5)}),
        (
            "ValueError: infinite value in A_eq",
            {
                "eq_shape": (1, 2),
                "eq_value": _floats([-inf]),
                "eq_row": _ints([0]),
                "eq_column": _ints([1]),
                "b_eq": _floats([1.0]),
            },
        ),
        ("ValueError: b_eq with other rows than A_eq", {"b_eq": _floats([1.0])}),
        (
            "ValueError: NaN in b_eq",
            {
                "eq_shape": (1, 2),
                "eq_value": _floats([1.0]),
                "eq_row": _ints([0]),
                "eq_column": _ints([1]),
                "b_eq": _floats([np.nan]),
            },
        ),
        (
            "ValueError: three pairs of bounds for two variables",
            {"bounds": _floats([[0.0, 1.0]] * 3)},
        ),
        ("ValueError: no bounds", {"bounds": _floats([]).reshape(0, 2)}),
        (
            "the cost is checked before the matrices",
            {"c": _floats([np.nan, 1.0]), "ub_shape": (2, 3), "b_ub": _floats([inf])},
        ),
    ]
    for label, changes in broken:
        cases.append((label, replace(simple, **changes), None))
    rng = np.random.default_rng(SEED + 1)
    for index, (variables, rows, equalities) in enumerate(
        [(6, 5, 1), (12, 20, 3), (25, 40, 6), (40, 30, 10), (60, 90, 12), (8, 30, 0)]
    ):
        program = _random_program(rng, variables, rows, equalities)
        cases.append(
            (
                f"random program {index}: {variables} variables, {rows} rows with slack, "
                f"{equalities} equalities",
                program,
                None,
            )
        )
        if index == 4:
            cases.append((f"random program {index}, time limit of 0", program, 0.0))
            cases.append((f"random program {index}, time limit of 1 ns", program, 1e-9))
    return cases


# --------------------------------------------------------------------------- cases


def _csr_case() -> Case:
    case = Case(
        "linprog/csr_from_entries",
        csr_from_entries,
        "csr_matrix((value, (row, column)), shape=(rows, columns)): entries in order, unsorted "
        "columns, the same entry up to 16 times in a row (added in the order of the input), "
        "stored zeros, zeros of both signs, empty rows, no entries, indices outside the shape "
        f"(ValueError), and random matrices (seed {SEED + 2}) with and without repeated entries.",
    )
    labelled: list[tuple[str, list[float], list[int], list[int], int, int]] = [
        ("no entries", [], [], [], 3, 4),
        ("no rows", [], [], [], 0, 4),
        ("sorted entries", [1.5, -2.5, 3.5], [0, 0, 2], [0, 3, 1], 3, 4),
        (
            "unsorted rows and columns",
            [1.5, -2.5, 3.5, 4.5, 5.5],
            [2, 0, 2, 1, 0],
            [3, 2, 0, 1, 0],
            3,
            4,
        ),
        ("the ramp row of the heat plan", [0.001, -1.0, -0.002], [0, 0, 0], [5, 9, 4], 1, 12),
        ("an entry three times", [0.1, 0.2, 0.3, 1.0], [0, 0, 0, 0], [1, 1, 1, 0], 1, 2),
        (
            "sum that depends on the order",
            [1e16, 1.0, -1e16, 1.0],
            [0, 0, 0, 0],
            [2, 2, 2, 2],
            1,
            3,
        ),
        ("stored zeros stay", [0.0, -0.0, 2.0], [0, 1, 1], [1, 0, 1], 2, 2),
        ("zeros of both signs added", [-0.0, 0.0, -0.0, -0.0], [0, 0, 1, 1], [0, 0, 1, 1], 2, 2),
        ("entries that cancel stay as a zero", [1.25, -1.25], [0, 0], [1, 1], 1, 2),
        (
            "16 entries of one row, 4 columns",
            [0.1 * (k + 1) for k in range(16)],
            [0] * 16,
            [(7 * k) % 4 for k in range(16)],
            1,
            4,
        ),
        ("row index outside", [1.0, 2.0], [0, 3], [0, 1], 3, 2),
        ("column index outside", [1.0, 2.0], [0, 1], [0, 2], 3, 2),
        ("negative row index", [1.0, 2.0], [0, -1], [0, 1], 3, 2),
        ("negative column index", [1.0, 2.0], [0, 1], [-2, 1], 3, 2),
        ("row and column outside: the row is reported", [1.0], [5], [7], 3, 2),
        ("row too large and column negative", [1.0, 1.0], [5, 0], [0, -7], 3, 2),
    ]
    for label, value, row, column, rows, columns in labelled:
        case.call(label, _floats(value), _ints(row), _ints(column), rows, columns)
    rng = np.random.default_rng(SEED + 2)
    for index, (rows, columns, entries) in enumerate(
        [(5, 5, 12), (40, 30, 200), (3, 60, 48), (200, 8, 900), (1, 16, 16), (30, 1000, 400)]
    ):
        random_row = rng.integers(0, rows, entries)
        random_column = rng.integers(0, columns, entries)
        # Repeated entries of a row are added in the order of the input only up to 16 entries
        # per row (above, std::sort is not stable): the Rust port rejects longer rows with a
        # repeated entry. The heat plan has at most 5 entries per row and none twice.
        if index == 2:  # 16 entries in every row, some of them twice
            random_row = np.arange(entries) % rows
        if index == 5:  # rows of more than 16 entries, no entry twice
            random_column = rng.permutation(columns)[:entries]
        case.call(
            f"random {index}: {rows} x {columns}, {entries} entries",
            rng.normal(size=entries),
            random_row,
            random_column,
            rows,
            columns,
        )
    return case


def _options_case() -> Case:
    case = Case(
        "linprog/highs_options",
        highs_options,
        "Every option of HiGHS after linprog(method='highs') passed its options, without and "
        "with a time limit; a negative limit is rejected with a warning and keeps the default.",
    )
    for label, limit in (
        ("no time limit", None),
        ("1 ms", 1e-3),
        ("12.345 s", 12.345),
        ("infinite", np.inf),
        ("NaN", np.nan),
        ("negative", -0.5),
        ("zero", 0.0),
    ):
        case.call(label, limit)
    return case


def _status_case() -> Case:
    case = Case(
        "linprog/status_message",
        status_message,
        "scipy's status and message for every model status of HiGHS and for numbers HiGHS "
        "does not use.",
    )
    for code in range(-1, 22):
        case.call(f"model status {code}", code, f"text of {code}")
    return case


def _check_case() -> Case:
    case = Case(
        "linprog/check_result",
        check_result,
        "_check_result as linprog calls it after HiGHS: solutions that hold bounds and rows, "
        "that miss them by the tolerance sqrt(1e-9) * 10 and by one step more, NaNs, no "
        "solution, and every status; bounds that numpy broadcasts against x (one pair for all "
        "variables, several pairs for one variable).",
    )
    tol = float(np.sqrt(1e-9) * 10)
    above = float(np.nextafter(tol, np.inf))
    inf = np.inf
    bounds = _floats([[0.0, 2.0], [-1.0, inf], [-inf, 5.0]])
    x = _floats([1.0, 3.0, -4.0])
    slack = _floats([0.5, 0.0])
    con = _floats([0.0])
    variants: list[tuple[str, Any, float, Any, Any]] = [
        ("solution inside", x, 1.5, slack, con),
        ("x below its lower bound by the tolerance", _floats([-tol, 3.0, -4.0]), 1.5, slack, con),
        ("x below its lower bound by more", _floats([-above, 3.0, -4.0]), 1.5, slack, con),
        (
            "x above its upper bound by the tolerance",
            _floats([2.0 + tol, 3.0, -4.0]),
            1.5,
            slack,
            con,
        ),
        ("x above its upper bound by more", _floats([1.0, 3.0, 5.001]), 1.5, slack, con),
        ("slack of minus the tolerance", x, 1.5, _floats([-tol, 0.0]), con),
        ("slack below minus the tolerance", x, 1.5, _floats([0.5, -above]), con),
        ("residual of the tolerance", x, 1.5, slack, _floats([-tol])),
        ("residual above the tolerance", x, 1.5, slack, _floats([above])),
        ("negative residual above the tolerance", x, 1.5, slack, _floats([-above])),
        ("NaN in x", _floats([1.0, np.nan, -4.0]), 1.5, slack, con),
        ("NaN objective", x, np.nan, slack, con),
        ("NaN slack", x, 1.5, _floats([np.nan, 0.0]), con),
        ("NaN residual", x, 1.5, slack, _floats([np.nan])),
        ("infinite x", _floats([1.0, inf, -inf]), 1.5, slack, con),
        ("no rows", x, 1.5, _floats([]), _floats([])),
        ("no solution", None, np.nan, _floats([]), _floats([])),
    ]
    for label, solution, fun, residual, equal in variants:
        for status in range(5):
            case.call(
                f"{label}, status {status}",
                solution,
                fun,
                status,
                residual,
                equal,
                bounds,
                f"message of status {status}",
            )
    # numpy broadcasts the bounds against x: one pair for every variable, or for one
    # variable every pair (linprog itself passes one pair per variable).
    broadcast: list[tuple[str, list[float], list[list[float]]]] = [
        ("one pair of bounds for both variables, x[1] above it", [0.0, 2.0], [[0.0, 1.0]]),
        ("one pair of bounds for both variables, held", [0.0, 0.5], [[0.0, 1.0]]),
        (
            "one variable, three pairs of bounds, one missed",
            [0.5],
            [[0.0, 1.0], [0.0, 2.0], [1.0, 2.0]],
        ),
        ("one variable, three pairs of bounds, held", [1.5], [[0.0, 2.0], [1.0, 2.0], [-1.0, 3.0]]),
        ("one variable, no pairs of bounds", [7.0], []),
    ]
    for label, solution, pairs in broadcast:
        case.call(
            f"{label}, status 0",
            _floats(solution),
            1.5,
            0,
            slack,
            con,
            _floats(pairs).reshape(-1, 2),
            "message of status 0",
        )
    # Shapes numpy cannot broadcast raise its ValueError (the message ends in a space), but
    # only after the early returns for no solution and for NaNs.
    three = [[0.0, 1.0]] * 3
    refused: list[tuple[str, Any, float, list[list[float]]]] = [
        ("two variables, three pairs of bounds: ValueError", [0.0, 0.0], 1.5, three),
        ("two variables, no pairs of bounds: ValueError", [0.0, 0.0], 1.5, []),
        ("no variables, three pairs of bounds: ValueError", [], 1.5, three),
        (
            "two variables, three pairs of bounds, NaN in x: no ValueError",
            [np.nan, 0.0],
            1.5,
            three,
        ),
        (
            "two variables, three pairs of bounds, NaN objective: no ValueError",
            [0.0, 0.0],
            np.nan,
            three,
        ),
        ("no solution, three pairs of bounds: no ValueError", None, np.nan, three),
    ]
    for label, solution, fun, pairs in refused:
        for status in (0, 2):
            case.call(
                f"{label}, status {status}",
                None if solution is None else _floats(solution),
                fun,
                status,
                slack,
                con,
                _floats(pairs).reshape(-1, 2),
                f"message of status {status}",
            )
    return case


def _version_case() -> Case:
    case = Case(
        "linprog/highs_version",
        highs_version,
        "Version and commit of the HiGHS inside scipy; the Rust crate compiles the same.",
    )
    case.call("version")
    return case


def record() -> list[Case]:
    """Record the cases of the solver layer."""
    # tests/ of the checkout the reference is imported from, as the module
    # ``tests.test_searchscenarios``: ``reference.check_loaded`` then checks its origin.
    root = str(reference.source_checkout())
    if root not in sys.path:
        sys.path.insert(0, root)
    scenarios: Any = importlib.import_module("tests.test_searchscenarios")

    real = [*houses(scenarios), *searches(scenarios)]
    made = hand_made()

    reference_case = Case(
        "linprog/solve_heatplan",
        solve,
        "The programs plan_heat hands to linprog, captured from the reference: houses with only "
        f"a heat pump (random weather, prices and comfort bands, seed {SEED}; slots of 15, 30 "
        "and 60 minutes, two and three states, electric limit, weighted shortfall, blocked "
        "period, negative prices) planned from the idle plan, and programs of whole searches of "
        "plants with batteries and vehicles (tests/test_searchscenarios.py). The matrices are "
        "the entries of heatplan._Rows in coordinate form. Each result was compared with the "
        "one plan_heat got.",
    )
    for label, found in real:
        result = reference_case.call(label, *found.program.arguments(), None)
        same = (
            result is not None
            and result["status"] == found.status
            and (found.x is None) == (result["x"] is None)
            and (found.x is None or np.array_equal(found.x, result["x"]))
        )
        if not same:
            raise ValueError(f"{label}: the wrapper does not repeat the call of plan_heat")

    made_case = Case(
        "linprog/solve_other",
        solve,
        "Programs the heat plan does not build: time limits that are not hit, limits of 0 and "
        "1 ns whose outcome follows from where HiGHS looks at its clock, infeasible, "
        "unbounded and degenerate programs, bounds that are NaN or contradict, stored zeros, "
        "repeated entries, empty rows and columns, arguments linprog rejects (ValueError), and "
        f"random sparse programs with a slack per row (seed {SEED + 1}).",
    )
    for label, program, limit in made:
        made_case.call(label, *program.arguments(), limit)

    input_case = Case(
        "linprog/highs_input",
        highs_input,
        "The arrays scipy passes to HiGHS (_highs_wrapper) for programs of the heat plan and "
        "hand-made ones: cost, the matrix column by column, row sides and bounds.",
    )
    for label, found in (real[0], real[1], real[4], real[6], real[-1]):
        input_case.call(label, *found.program.arguments())
    for label, program, _ in made:
        if not label.startswith(("ValueError", "the cost", "random")) and "time limit" not in label:
            input_case.call(label, *program.arguments())

    sweep_case = Case(
        "linprog/solve_variants",
        solve_variants,
        "Digests of the results of variants of captured programs: every value of the chosen "
        "parts (1 cost, 2 matrices, 4 right hand sides, 8 bounds) times a random factor from "
        "splitmix64, continuous (levels 0) or in steps that keep ties (levels > 0). The "
        "program is recorded once, the variants are computed from it. Per variant: status, "
        "success, message, nit, crossover_nit, fun, and digests of x, of x with slack, con "
        "and the marginals, and of the four residual arrays.",
    )
    bases = [real[0], real[1], real[2], real[4], real[6], real[11], real[12], real[-1], real[-4]]
    seed = SEED
    for label, found in bases:
        for amplitude, parts, levels, count in (
            (0.05, COST | MATRIX | SIDES | BOUNDS, 0, 16),
            (0.3, COST | SIDES, 0, 16),
            (0.5, COST, 4, 16),
            (0.25, COST | SIDES | BOUNDS, 2, 16),
        ):
            sweep_case.call(
                f"{label}; amplitude {amplitude}, parts {parts}, levels {levels}",
                *found.program.arguments(),
                seed,
                count,
                amplitude,
                parts,
                levels,
            )
            seed += 1000

    return [
        _version_case(),
        _status_case(),
        _check_case(),
        _csr_case(),
        _options_case(),
        input_case,
        reference_case,
        made_case,
        sweep_case,
    ]
