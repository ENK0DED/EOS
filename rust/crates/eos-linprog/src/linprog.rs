//! `scipy.optimize.linprog(c, A_ub=, b_ub=, A_eq=, b_eq=, bounds=, method="highs",
//! options=)` for sparse constraint matrices, as `heatplan.py:plan_heat` calls it.
//!
//! Python sources (scipy 1.17.1), in the order of the call:
//!
//! - `scipy/optimize/_linprog.py:linprog`
//! - `scipy/optimize/_linprog_util.py:_parse_linprog`, `_clean_inputs`, `_check_result`
//! - `scipy/optimize/_linprog_highs.py:_linprog_highs`, `_highs_to_scipy_status_message`
//! - `scipy/optimize/_highspy/_highs_wrapper.py:_highs_wrapper` (in [`crate::highs`])
//!
//! Not ported, because the heat plan does not use them: dense matrices, `integrality`,
//! `x0`, `callback`, the methods other than `"highs"` and the options other than
//! `time_limit`.

use std::fmt;

use eos_numeric::PyException;

use crate::highs::{
    self, ExceptionKind, FloatEnvironment, MODEL_STATUS_OPTIMAL, Model, SolveError, WrapperResult,
};
use crate::sparse::{CsrMatrix, HIGHS_INT_MAX, SparseError, check_sizes_within, vstack_to_csc};
use crate::worker::{self, WorkerError};

/// The arguments of `linprog` that describe the program:
/// minimise `c @ x` with `A_ub @ x <= b_ub`, `A_eq @ x == b_eq` and `bounds`.
#[derive(Debug, Clone, Copy)]
pub struct Problem<'a> {
    /// `c`: the coefficients of the objective.
    pub c: &'a [f64],
    /// `A_ub`: the matrix of the inequality rows.
    pub a_ub: &'a CsrMatrix,
    /// `b_ub`: the right hand sides of the inequality rows.
    pub b_ub: &'a [f64],
    /// `A_eq`: the matrix of the equality rows.
    pub a_eq: &'a CsrMatrix,
    /// `b_eq`: the right hand sides of the equality rows.
    pub b_eq: &'a [f64],
    /// `bounds`: `[lower, upper]` of every variable, the rows of the array the heat plan
    /// builds with `np.column_stack([lower, upper])`. A NaN means no bound, as in scipy.
    /// One pair alone holds for all variables.
    pub bounds: &'a [[f64; 2]],
}

/// The `options` of `linprog` the heat plan uses.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Options {
    /// `time_limit`: the time HiGHS may take [s]; None for no limit. A solve that runs
    /// into the limit ends with status 1, so its outcome depends on the speed of the
    /// machine, in the reference as here.
    pub time_limit: Option<f64>,
}

/// Residuals and marginals of one group of constraints (`ineqlin`, `eqlin`, `lower`,
/// `upper` of scipy's result). Both are None when the solver has no solution.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Sensitivity {
    /// `residual`.
    pub residual: Option<Vec<f64>>,
    /// `marginals`.
    pub marginals: Option<Vec<f64>>,
}

/// The `OptimizeResult` of `linprog`.
///
/// `heatplan.py:plan_heat` reads `status`, `x` and `message`.
#[derive(Debug, Clone, PartialEq)]
pub struct OptimizeResult {
    /// `x`: the values of the variables; None unless HiGHS found the optimum.
    pub x: Option<Vec<f64>>,
    /// `fun`: the objective value; None without solution.
    pub fun: Option<f64>,
    /// `slack`: `b_ub - A_ub @ x`; None without solution.
    pub slack: Option<Vec<f64>>,
    /// `con`: `b_eq - A_eq @ x`; None without solution.
    pub con: Option<Vec<f64>>,
    /// `status`: 0 optimal, 1 iteration or time limit, 2 infeasible, 3 unbounded, 4 other.
    pub status: i64,
    /// `success`: `status == 0`.
    pub success: bool,
    /// `message`.
    pub message: String,
    /// `nit`: the iterations of the simplex, or of the interior point method if 0.
    pub nit: i64,
    /// `crossover_nit`; None if HiGHS reported an error before it solved.
    pub crossover_nit: Option<i64>,
    /// `ineqlin`: slack and duals of the inequality rows.
    pub ineqlin: Sensitivity,
    /// `eqlin`: residuals and duals of the equality rows.
    pub eqlin: Sensitivity,
    /// `lower`: `x - lower` and the duals of the lower bounds.
    pub lower: Sensitivity,
    /// `upper`: `upper - x` and the duals of the upper bounds.
    pub upper: Sensitivity,
    /// The messages of the `OptimizeWarning`s scipy emits during the call. The heat plan
    /// cannot cause one: its time limit is at least 1 ms.
    pub warnings: Vec<String>,
}

/// An argument `_clean_inputs` rejects with a `ValueError`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidInput {
    /// `c` is empty.
    CostShape,
    /// `c` holds a NaN or an infinity.
    CostNotFinite,
    /// `A_ub` has not as many columns as `c` has values.
    UpperMatrixShape,
    /// `A_ub` holds a NaN or an infinity.
    UpperMatrixNotFinite,
    /// `b_ub` has not as many values as `A_ub` has rows.
    UpperSideShape,
    /// `b_ub` holds a NaN or an infinity.
    UpperSideNotFinite,
    /// `A_eq` has not as many columns as `c` has values.
    EqualMatrixShape,
    /// `A_eq` holds a NaN or an infinity.
    EqualMatrixNotFinite,
    /// `b_eq` has not as many values as `A_eq` has rows.
    EqualSideShape,
    /// `b_eq` holds a NaN or an infinity.
    EqualSideNotFinite,
    /// `bounds` has neither one pair nor one pair per variable; the number of pairs.
    BoundsShape(usize),
}

impl fmt::Display for InvalidInput {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::CostShape => {
                "c must be a 1-D array and must not have more than one non-singleton dimension"
            }
            Self::CostNotFinite => "c must not contain values inf, nan, or None",
            Self::UpperMatrixShape => {
                "A_ub must have exactly two dimensions, and the number of columns in A_ub \
                 must be equal to the size of c"
            }
            Self::UpperMatrixNotFinite => "A_ub must not contain values inf, nan, or None",
            Self::UpperSideShape => {
                "b_ub must be a 1-D array; b_ub must not have more than one non-singleton \
                 dimension and the number of rows in A_ub must equal the number of values \
                 in b_ub"
            }
            Self::UpperSideNotFinite => "b_ub must not contain values inf, nan, or None",
            Self::EqualMatrixShape => {
                "A_eq must have exactly two dimensions, and the number of columns in A_eq \
                 must be equal to the size of c"
            }
            Self::EqualMatrixNotFinite => "A_eq must not contain values inf, nan, or None",
            Self::EqualSideShape => {
                "b_eq must be a 1-D array; b_eq must not have more than one non-singleton \
                 dimension and the number of rows in A_eq must equal the number of values \
                 in b_eq"
            }
            Self::EqualSideNotFinite => "b_eq must not contain values inf, nan, or None",
            Self::BoundsShape(pairs) => {
                return write!(
                    formatter,
                    "Invalid input for linprog: unable to interpret bounds with this \
                     dimension tuple: ({pairs}, 2)."
                );
            }
        };
        write!(formatter, "Invalid input for linprog: {text}")
    }
}

/// An exception of `linprog`. `Display` is the message of the Python exception,
/// [`LinprogError::python_type`] the name of its class: `plan_heat` logs both.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinprogError {
    /// `ValueError` of `_clean_inputs`.
    InvalidInput(InvalidInput),
    /// `ValueError` of numpy in `_check_result`: the bounds do not broadcast against `x`.
    /// [`linprog()`] passes one pair per variable, so it does not raise it.
    Broadcast(BroadcastError),
    /// A C++ exception of HiGHS, which scipy's binding raises as a Python exception.
    Solver {
        /// The Python exception class.
        kind: ExceptionKind,
        /// `what()` of the exception.
        message: String,
    },
    /// Not an exception of scipy: the program is larger than this port passes on.
    TooLarge(SparseError),
    /// Not an exception of scipy: the floating point environment of the solver thread is
    /// not the one of the reference (flush to zero, denormals as zero or another rounding),
    /// checked before every solve. The usual cause is a binary linked with `-ffast-math`.
    FloatEnvironment(FloatEnvironment),
    /// Not an exception of scipy: the solver thread of the process could not be started,
    /// or it ended.
    SolverThread,
    /// Not an exception of scipy: the Rust code of the solve panicked on the solver thread
    /// (a bug of this crate); the text of the panic. The thread keeps serving later solves.
    /// Only with `panic = "unwind"`: under `panic = "abort"` the panic ends the process.
    SolvePanicked(String),
}

impl LinprogError {
    /// The name of the Python exception class (`type(exc).__name__`).
    #[must_use]
    pub fn python_type(&self) -> &'static str {
        match self {
            Self::InvalidInput(_) | Self::Broadcast(_) => "ValueError",
            Self::Solver { kind, .. } => kind.python_type(),
            Self::TooLarge(_)
            | Self::FloatEnvironment(_)
            | Self::SolverThread
            | Self::SolvePanicked(_) => "RuntimeError",
        }
    }
}

impl fmt::Display for LinprogError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(input) => input.fmt(formatter),
            Self::Broadcast(error) => error.fmt(formatter),
            Self::Solver { message, .. } => formatter.write_str(message),
            Self::TooLarge(error) => error.fmt(formatter),
            Self::FloatEnvironment(environment) => environment.fmt(formatter),
            Self::SolverThread => {
                formatter.write_str("the solver thread of the process is not available")
            }
            Self::SolvePanicked(message) => {
                write!(
                    formatter,
                    "a solve panicked on the solver thread: {message}"
                )
            }
        }
    }
}

impl std::error::Error for LinprogError {}

impl PyException for LinprogError {
    fn class_name(&self) -> &'static str {
        self.python_type()
    }
}

impl From<SolveError> for LinprogError {
    fn from(error: SolveError) -> Self {
        match error {
            SolveError::Exception(kind, message) => Self::Solver { kind, message },
            SolveError::FloatEnvironment(environment) => Self::FloatEnvironment(environment),
        }
    }
}

impl From<BroadcastError> for LinprogError {
    fn from(error: BroadcastError) -> Self {
        Self::Broadcast(error)
    }
}

impl From<WorkerError> for LinprogError {
    fn from(error: WorkerError) -> Self {
        match error {
            WorkerError::Unavailable => Self::SolverThread,
            WorkerError::Panicked(message) => Self::SolvePanicked(message),
        }
    }
}

fn all_finite(values: &[f64]) -> bool {
    values.iter().all(|value| value.is_finite())
}

/// The checks of `_linprog_util.py:_clean_inputs` for one-dimensional arrays and sparse
/// matrices, in its order. Allocates nothing.
fn check_inputs(problem: &Problem<'_>) -> Result<(), InvalidInput> {
    let n_x = problem.c.len();
    if n_x == 0 {
        return Err(InvalidInput::CostShape);
    }
    if !all_finite(problem.c) {
        return Err(InvalidInput::CostNotFinite);
    }
    if problem.a_ub.columns() != n_x {
        return Err(InvalidInput::UpperMatrixShape);
    }
    if !all_finite(problem.a_ub.data()) {
        return Err(InvalidInput::UpperMatrixNotFinite);
    }
    if problem.b_ub.len() != problem.a_ub.rows() {
        return Err(InvalidInput::UpperSideShape);
    }
    if !all_finite(problem.b_ub) {
        return Err(InvalidInput::UpperSideNotFinite);
    }
    if problem.a_eq.columns() != n_x {
        return Err(InvalidInput::EqualMatrixShape);
    }
    if !all_finite(problem.a_eq.data()) {
        return Err(InvalidInput::EqualMatrixNotFinite);
    }
    if problem.b_eq.len() != problem.a_eq.rows() {
        return Err(InvalidInput::EqualSideShape);
    }
    if !all_finite(problem.b_eq) {
        return Err(InvalidInput::EqualSideNotFinite);
    }
    if problem.bounds.len() != n_x && problem.bounds.len() != 1 {
        return Err(InvalidInput::BoundsShape(problem.bounds.len()));
    }
    Ok(())
}

/// The bounds `_clean_inputs` returns for arguments [`check_inputs`] accepted: one pair per
/// variable, a NaN replaced by "no bound".
fn clean_bounds(problem: &Problem<'_>) -> Vec<[f64; 2]> {
    let mut bounds = if problem.bounds.len() == problem.c.len() {
        problem.bounds.to_vec()
    } else {
        vec![problem.bounds[0]; problem.c.len()]
    };
    for [lower, upper] in &mut bounds {
        if lower.is_nan() {
            *lower = f64::NEG_INFINITY;
        }
        if upper.is_nan() {
            *upper = f64::INFINITY;
        }
    }
    bounds
}

/// `_linprog_highs.py:_highs_to_scipy_status_message`: the status and the message of scipy
/// for a model status of HiGHS (`HighsModelStatus` as a number) and its message.
#[must_use]
pub fn status_message(model_status: i32, highs_message: &str) -> (i64, String) {
    let (status, text) = match model_status {
        // kNotset, kLoadError, kPresolveError, kSolveError, kPostsolveError, kModelEmpty,
        // kObjectiveBound, kObjectiveTarget
        0 | 1 | 3 | 4 | 5 | 6 | 11 | 12 => (4, ""),
        // kModelError
        2 => (2, ""),
        MODEL_STATUS_OPTIMAL => (0, "Optimization terminated successfully. "),
        // kInfeasible
        8 => (2, "The problem is infeasible. "),
        // kUnboundedOrInfeasible
        9 => (4, "The problem is unbounded or infeasible. "),
        // kUnbounded
        10 => (3, "The problem is unbounded. "),
        // kTimeLimit
        13 => (1, "Time limit reached. "),
        // kIterationLimit
        14 => (1, "Iteration limit reached. "),
        _ => (4, "The HiGHS status code was not recognized. "),
    };
    (
        status,
        format!("{text}(HiGHS Status {model_status}: {highs_message})"),
    )
}

/// The tolerance of `_check_result`: `np.sqrt(tol) * 10` with the default `tol` of 1e-9.
fn check_tolerance() -> f64 {
    1e-9_f64.sqrt() * 10.0
}

/// The message of `_check_result` for a solution that misses bounds or rows by more than
/// its tolerance (`f"{tol:.2E}"` of [`check_tolerance`]).
const INFEASIBLE_SOLUTION_MESSAGE: &str = "The solution does not satisfy the constraints within the required tolerance of \
     3.16E-04, yet no errors were raised and there is no certificate of infeasibility or \
     unboundedness. Check whether the slack and constraint residuals are acceptable; if \
     not, consider enabling presolve, adjusting the tolerance option(s), and/or using a \
     different method. Please consider submitting a bug report.";

/// The message of `_check_result` for a solver that reports the optimum without solution.
const NO_SOLUTION_MESSAGE: &str = "The solver did not provide a solution nor did it report a failure. Please submit a bug \
     report.";

/// The message of `_check_result` for a feasible solution of a program reported infeasible.
const FEASIBLE_NOT_OPTIMAL_MESSAGE: &str = "The solution is feasible, but the solver did not report that the solution was optimal. \
     Please try a different method.";

/// The `ValueError` numpy raises when `x` and the bounds of [`check_result`] do not
/// broadcast: `Display` is numpy's message, with its closing space.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BroadcastError {
    /// The length of `x`.
    pub x: usize,
    /// The number of pairs of bounds.
    pub bounds: usize,
}

impl BroadcastError {
    /// The name of the Python exception class.
    #[must_use]
    pub fn python_type(&self) -> &'static str {
        "ValueError"
    }
}

impl fmt::Display for BroadcastError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "operands could not be broadcast together with shapes ({},) ({},) ",
            self.x, self.bounds
        )
    }
}

impl std::error::Error for BroadcastError {}

impl PyException for BroadcastError {
    fn class_name(&self) -> &'static str {
        self.python_type()
    }
}

/// Whether every value of `x` lies within its bounds, widened by `tol`:
/// `np.all((x >= bounds[:, 0] - tol) & (x <= bounds[:, 1] + tol))`, with the broadcasting
/// of numpy. A comparison with NaN fails.
fn bounds_hold(x: &[f64], bounds: &[[f64; 2]], tol: f64) -> Result<bool, BroadcastError> {
    let holds = |value: f64, [lower, upper]: [f64; 2]| value >= lower - tol && value <= upper + tol;
    if bounds.len() == x.len() {
        Ok(x.iter()
            .zip(bounds)
            .all(|(&value, &pair)| holds(value, pair)))
    } else if let [pair] = bounds {
        Ok(x.iter().all(|&value| holds(value, *pair)))
    } else if let [value] = x {
        Ok(bounds.iter().all(|&pair| holds(*value, pair)))
    } else {
        Err(BroadcastError {
            x: x.len(),
            bounds: bounds.len(),
        })
    }
}

/// `_linprog_util.py:_check_result` with the default tolerance, for a program without
/// integer variables: checks that the solution holds bounds and rows within
/// `sqrt(1e-9) * 10` and has no NaN. Returns the status and the message `linprog` reports.
///
/// `x` is None if the solver has no solution; `slack` and `con` belong to `x`. `bounds`
/// broadcasts against `x` as in numpy: one pair per variable, or one pair for all
/// variables, or, for one variable, any number of pairs that all must hold (none holds
/// trivially). [`linprog()`] always passes one pair per variable.
///
/// # Errors
///
/// [`BroadcastError`], numpy's `ValueError`, for other lengths of `bounds` and `x`. As in
/// scipy it is raised only where the bounds are compared: not without a solution and not
/// when `x`, `fun`, `slack` or `con` holds a NaN. `linprog` cannot pass such lengths.
pub fn check_result(
    x: Option<&[f64]>,
    fun: f64,
    status: i64,
    slack: &[f64],
    con: &[f64],
    bounds: &[[f64; 2]],
    message: &str,
) -> Result<(i64, String), BroadcastError> {
    let tol = check_tolerance();
    let Some(x) = x else {
        // HiGHS does not provide x if infeasible/unbounded
        if status == 0 {
            return Ok((4, NO_SOLUTION_MESSAGE.to_owned()));
        }
        return Ok((status, message.to_owned()));
    };
    let contains_nans = x.iter().any(|value| value.is_nan())
        || fun.is_nan()
        || slack.iter().any(|value| value.is_nan())
        || con.iter().any(|value| value.is_nan());
    let is_feasible = if contains_nans {
        false
    } else {
        let invalid_bounds = !bounds_hold(x, bounds, tol)?;
        let invalid_slack = status != 3 && slack.iter().any(|&value| value < -tol);
        let invalid_con = status != 3 && con.iter().any(|&value| value.abs() > tol);
        !(invalid_bounds || invalid_slack || invalid_con)
    };
    Ok(if status == 0 && !is_feasible {
        (4, INFEASIBLE_SOLUTION_MESSAGE.to_owned())
    } else if status == 2 && is_feasible {
        (4, FEASIBLE_NOT_OPTIMAL_MESSAGE.to_owned())
    } else {
        (status, message.to_owned())
    })
}

/// The message of the `OptimizeWarning` for an option value HiGHS does not accept.
const INVALID_OPTION_VALUE: &str = "Invalid option value.";

/// The arrays `_linprog_highs` passes to `_highs_wrapper`: the program as HiGHS gets it.
#[derive(Debug, Clone, PartialEq)]
pub struct HighsInput {
    /// `c`: the objective coefficients.
    pub c: Vec<f64>,
    /// `A.indptr` of the matrix by columns: the entries of column `j` are
    /// `indptr[j]..indptr[j + 1]`.
    pub indptr: Vec<i32>,
    /// `A.indices`: the row of every entry. The inequality rows come first.
    pub indices: Vec<i32>,
    /// `A.data`: the value of every entry.
    pub data: Vec<f64>,
    /// `lhs`: the lower side of every row.
    pub lhs: Vec<f64>,
    /// `rhs`: the upper side of every row.
    pub rhs: Vec<f64>,
    /// `lb`: the lower bound of every variable.
    pub lb: Vec<f64>,
    /// `ub`: the upper bound of every variable.
    pub ub: Vec<f64>,
}

/// `_parse_linprog` and the part of `_linprog_highs` before the solve: checks the
/// arguments and returns the model for HiGHS and the cleaned bounds.
fn highs_model(problem: &Problem<'_>) -> Result<(Model, Vec<[f64; 2]>), LinprogError> {
    highs_model_within(problem, HIGHS_INT_MAX, &mut |_| {})
}

/// Returns `buffer` after it calls `built` with `name`: every buffer of
/// [`highs_model_within`] is made in the argument of this function, so the observation of
/// the tests moves with the allocation.
fn observed<T>(built: &mut dyn FnMut(&'static str), name: &'static str, buffer: T) -> T {
    built(name);
    buffer
}

/// [`highs_model`] for a solver whose largest size is `largest`
/// ([`check_sizes_within`]). `built` is called with the name of every buffer the model
/// needs, when it is built: the tests see that none is built for a program that is too
/// large.
fn highs_model_within(
    problem: &Problem<'_>,
    largest: usize,
    built: &mut dyn FnMut(&'static str),
) -> Result<(Model, Vec<[f64; 2]>), LinprogError> {
    check_inputs(problem).map_err(LinprogError::InvalidInput)?;
    // Not a check of scipy: the sizes HiGHS computes from the program must fit 32 bits.
    // It comes before every buffer of the program, so a program too large for the solver
    // is refused before it takes memory.
    check_sizes_within(
        problem.a_ub.rows() + problem.a_eq.rows(),
        problem.c.len(),
        problem.a_ub.data().len() + problem.a_eq.data().len(),
        largest,
    )
    .map_err(LinprogError::TooLarge)?;
    let bounds = observed(built, "bounds", clean_bounds(problem));

    // _linprog_highs: rows as lhs <= A x <= rhs, the inequality rows first.
    let n_ub = problem.b_ub.len();
    let col_lower = observed(
        built,
        "col_lower",
        bounds.iter().map(|pair| pair[0]).collect(),
    );
    let col_upper = observed(
        built,
        "col_upper",
        bounds.iter().map(|pair| pair[1]).collect(),
    );
    let row_lower = observed(built, "row_lower", {
        let mut row_lower = vec![f64::NEG_INFINITY; n_ub];
        row_lower.extend_from_slice(problem.b_eq);
        row_lower
    });
    let row_upper = observed(built, "row_upper", {
        let mut row_upper = problem.b_ub.to_vec();
        row_upper.extend_from_slice(problem.b_eq);
        row_upper
    });
    let matrix = observed(built, "matrix", vstack_to_csc(problem.a_ub, problem.a_eq));
    // `_replace_inf` changes nothing: the infinity of HiGHS is the IEEE infinity.
    let model = Model {
        cost: observed(built, "cost", problem.c.to_vec()),
        col_lower,
        col_upper,
        row_lower,
        row_upper,
        matrix,
    };
    Ok((model, bounds))
}

/// Returns what scipy passes to HiGHS for the program, without solving it. The golden
/// cases compare it with the arguments of `_highs_wrapper` in the reference.
///
/// # Errors
///
/// The `ValueError`s of [`linprog()`] for the arguments.
pub fn highs_input(problem: &Problem<'_>) -> Result<HighsInput, LinprogError> {
    let (model, _) = highs_model(problem)?;
    Ok(HighsInput {
        c: model.cost,
        indptr: model.matrix.indptr,
        indices: model.matrix.indices,
        data: model.matrix.data,
        lhs: model.row_lower,
        rhs: model.row_upper,
        lb: model.col_lower,
        ub: model.col_upper,
    })
}

/// Solves the linear program as `scipy.optimize.linprog` with `method="highs"` does and
/// returns its result, bit for bit.
///
/// The solve runs on the one solver thread of the process (see `worker.rs`); the call
/// blocks until its turn is over. It may be called from any thread.
///
/// # Errors
///
/// The exceptions of `linprog`: a `ValueError` for arguments that do not fit or are not
/// finite, and what a C++ exception of HiGHS becomes in Python. `plan_heat` catches them
/// all, logs class and message, and keeps the plan.
pub fn linprog(problem: &Problem<'_>, options: &Options) -> Result<OptimizeResult, LinprogError> {
    let (model, bounds) = highs_model(problem)?;
    let n_ub = problem.b_ub.len();

    let time_limit = options.time_limit;
    // The job owns the model and the bounds: nothing is shared with the caller, so a panic
    // of the job leaves no state behind that the caller could see. The arithmetic of the
    // result (the residuals) runs in the job too, in the float environment the solve was
    // checked in: the reference runs the whole call in its one-worker executor
    // (`heatplan.py:300`); on the caller, a rounding mode or a flush of subnormals of its
    // own changed the bits (`1 - 0.1` gave ...ccc rounded down or toward zero, a subnormal
    // residual +0 under flush to zero). Building the model on the caller only copies
    // values and tests them for NaN and infinity, which gives the same bits in every mode.
    worker::run(move || optimize_result(highs::solve(&model, time_limit)?, &model, &bounds, n_ub))?
}

/// `nit` of `_linprog_highs`: the iterations of the simplex, or of the interior point
/// method if the simplex made none; 0 without the counts.
fn nit(iterations: Option<[i64; 3]>) -> i64 {
    iterations.map_or(
        0,
        |[simplex, ipm, _]| if simplex != 0 { simplex } else { ipm },
    )
}

/// The part of `_linprog_highs` after `_highs_wrapper` and `_check_result` of `linprog`:
/// builds the `OptimizeResult` from the dict of the wrapper. `n_ub` is the number of
/// inequality rows, which come first in `model`.
///
/// # Errors
///
/// [`LinprogError::Broadcast`] if `bounds` does not broadcast against `x`; [`linprog()`]
/// passes one pair per variable.
fn optimize_result(
    wrapped: WrapperResult,
    model: &Model,
    bounds: &[[f64; 2]],
    n_ub: usize,
) -> Result<OptimizeResult, LinprogError> {
    let (status, message) = status_message(wrapped.model_status, &wrapped.message);
    let nit = nit(wrapped.iterations);
    let crossover_nit = wrapped.iterations.map(|[_, _, crossover]| crossover);
    let warnings = if wrapped.time_limit_rejected {
        vec![INVALID_OPTION_VALUE.to_owned()]
    } else {
        Vec::new()
    };

    let Some(solution) = wrapped.solution else {
        let (status, message) = check_result(None, f64::NAN, status, &[], &[], bounds, &message)?;
        return Ok(OptimizeResult {
            x: None,
            fun: None,
            slack: None,
            con: None,
            status,
            success: status == 0,
            message,
            nit,
            crossover_nit,
            ineqlin: Sensitivity::default(),
            eqlin: Sensitivity::default(),
            lower: Sensitivity::default(),
            upper: Sensitivity::default(),
            warnings,
        });
    };

    // Ax + s = b => Ax = b - s, split up by A_ub and A_eq
    let residual: Vec<f64> = model
        .row_upper
        .iter()
        .zip(&solution.row_value)
        .map(|(rhs, value)| rhs - value)
        .collect();
    let (slack, con) = residual.split_at(n_ub);
    let (marg_ineqlin, marg_eqlin) = solution.row_dual.split_at(n_ub);
    let lower_residual: Vec<f64> = solution
        .x
        .iter()
        .zip(&model.col_lower)
        .map(|(value, lower)| value - lower)
        .collect();
    let upper_residual: Vec<f64> = solution
        .x
        .iter()
        .zip(&model.col_upper)
        .map(|(value, upper)| upper - value)
        .collect();

    let (status, message) = check_result(
        Some(&solution.x),
        solution.fun,
        status,
        slack,
        con,
        bounds,
        &message,
    )?;

    Ok(OptimizeResult {
        fun: Some(solution.fun),
        slack: Some(slack.to_vec()),
        con: Some(con.to_vec()),
        status,
        success: status == 0,
        message,
        nit,
        crossover_nit,
        ineqlin: Sensitivity {
            residual: Some(slack.to_vec()),
            marginals: Some(marg_ineqlin.to_vec()),
        },
        eqlin: Sensitivity {
            residual: Some(con.to_vec()),
            marginals: Some(marg_eqlin.to_vec()),
        },
        lower: Sensitivity {
            residual: Some(lower_residual),
            marginals: Some(solution.marg_lower),
        },
        upper: Sensitivity {
            residual: Some(upper_residual),
            marginals: Some(solution.marg_upper),
        },
        x: Some(solution.x),
        warnings,
    })
}

/// Returns the value of every option of HiGHS for a solve with `options`, one
/// `name=value` per line: bools as `true` and `false`, floats as the 16 hex digits of
/// their bits. The golden cases compare it with the options of the reference.
///
/// # Errors
///
/// [`LinprogError::SolverThread`] if the solver thread is not available or HiGHS rejects
/// the options as a whole, [`LinprogError::SolvePanicked`] if the job panicked.
pub fn effective_options(options: &Options) -> Result<String, LinprogError> {
    let time_limit = options.time_limit;
    worker::run(move || highs::effective_options(time_limit))?.ok_or(LinprogError::SolverThread)
}

/// Returns `major.minor.patch githash` of the compiled HiGHS: `1.12.0 4f96ee8`, the HiGHS
/// of scipy 1.17.1.
#[must_use]
pub fn highs_version() -> String {
    highs::version()
}

#[cfg(test)]
mod tests {
    use super::{
        BroadcastError, INFEASIBLE_SOLUTION_MESSAGE, LinprogError, Problem, highs_model_within,
        nit, optimize_result,
    };
    use crate::highs::{
        FloatEnvironment, Model, Solution, SolveError, WrapperResult, record_test_exception,
    };
    use crate::sparse::{CscMatrix, CsrMatrix, SparseError};

    #[test]
    fn a_program_too_large_is_refused_before_a_buffer_is_built() {
        // c = [1, 2, 3], no rows, one pair of bounds for all variables. Of the sizes the
        // guard computes, `columns + 6400` = 6403 (`HVectorBase::setup`) is the largest
        // here. The test exercises the guard, which is conservative: whether HiGHS sets
        // up a simplex for a program without rows at all is not what it shows.
        let no_rows = CsrMatrix::from_entries(&[], 0, 3).expect("an empty matrix");
        let problem = Problem {
            c: &[1.0, 2.0, 3.0],
            a_ub: &no_rows,
            b_ub: &[],
            a_eq: &no_rows,
            b_eq: &[],
            bounds: &[[0.0, 1.0]],
        };
        let mut built = Vec::new();
        let refused = highs_model_within(&problem, 6402, &mut |name| built.push(name));
        assert_eq!(
            refused.map(|_| ()),
            Err(LinprogError::TooLarge(SparseError::TooLarge))
        );
        assert_eq!(built, Vec::<&str>::new(), "no buffer before the refusal");
        let mut built = Vec::new();
        let (model, bounds) = highs_model_within(&problem, 6403, &mut |name| built.push(name))
            .expect("a program that fits");
        assert_eq!(
            built,
            [
                "bounds",
                "col_lower",
                "col_upper",
                "row_lower",
                "row_upper",
                "matrix",
                "cost"
            ]
        );
        assert_eq!(bounds, vec![[0.0, 1.0]; 3]);
        assert_eq!(model.matrix.indptr, vec![0; 4]);
    }

    #[test]
    fn nit_counts_the_simplex_first() {
        assert_eq!(nit(Some([3, 5, 0])), 3);
        assert_eq!(nit(Some([0, 5, 7])), 5);
        assert_eq!(nit(None), 0);
    }

    /// `x <= 1` with `0 <= x <= 10`, and an optimal result of HiGHS with `x`.
    fn optimal(x: f64) -> (Model, WrapperResult) {
        let model = Model {
            cost: vec![1.0],
            col_lower: vec![0.0],
            col_upper: vec![10.0],
            row_lower: vec![f64::NEG_INFINITY],
            row_upper: vec![1.0],
            matrix: CscMatrix {
                rows: 1,
                columns: 1,
                indptr: vec![0, 1],
                indices: vec![0],
                data: vec![1.0],
            },
        };
        let wrapped = WrapperResult {
            model_status: 7,
            message: "Optimal".to_owned(),
            iterations: Some([1, 0, 0]),
            solution: Some(Solution {
                x: vec![x],
                row_value: vec![x],
                row_dual: vec![0.0],
                marg_lower: vec![0.0],
                marg_upper: vec![0.0],
                fun: x,
            }),
            time_limit_rejected: false,
        };
        (model, wrapped)
    }

    #[test]
    fn an_optimal_result_that_misses_a_row_is_downgraded() {
        // slack = 1 - 1.001 < -sqrt(1e-9) * 10
        let (model, wrapped) = optimal(1.001);
        let result =
            optimize_result(wrapped, &model, &[[0.0, 10.0]], 1).expect("bounds that broadcast");
        assert_eq!(result.slack, Some(vec![1.0 - 1.001]));
        assert_eq!(result.status, 4);
        assert!(
            !result.success,
            "success follows the status after the check"
        );
        assert_eq!(result.message, INFEASIBLE_SOLUTION_MESSAGE);
        assert_eq!(result.x, Some(vec![1.001]));
    }

    #[test]
    fn an_optimal_result_that_misses_an_equality_is_downgraded() {
        // x == 1 with 0 <= x <= 10, an optimal result of HiGHS with x = 1.001 and the
        // iteration counts simplex 3, interior point 5, crossover 7.
        let (mut model, mut wrapped) = optimal(1.001);
        model.row_lower = vec![1.0];
        wrapped.iterations = Some([3, 5, 7]);
        let result =
            optimize_result(wrapped, &model, &[[0.0, 10.0]], 0).expect("bounds that broadcast");
        assert_eq!(result.slack, Some(vec![]));
        // con = 1 - 1.001, beyond sqrt(1e-9) * 10
        assert_eq!(result.con, Some(vec![1.0 - 1.001]));
        assert_eq!(result.eqlin.residual, Some(vec![1.0 - 1.001]));
        assert_eq!(result.status, 4);
        assert!(!result.success);
        assert_eq!(result.message, INFEASIBLE_SOLUTION_MESSAGE);
        assert_eq!(result.nit, 3);
        assert_eq!(result.crossover_nit, Some(7));
    }

    #[test]
    fn an_exception_of_highs_keeps_its_python_class_and_text() {
        let classes = [
            (0, "MemoryError", "std::bad_alloc"),
            (2, "ValueError", "invalid argument"),
            (4, "IndexError", "out of range"),
            (6, "OverflowError", "overflow"),
            (7, "RuntimeError", "runtime"),
            (9, "RuntimeError", "Caught an unknown exception!"),
        ];
        for (exception, class, text) in classes {
            let error = LinprogError::from(
                record_test_exception(exception, text).expect_err("the probe throws"),
            );
            assert_eq!(error.python_type(), class, "exception class {exception}");
            assert_eq!(error.to_string(), text, "exception class {exception}");
        }
    }

    /// The environment with the differences `flush`, `zero` and `rounding`.
    fn environment(flush: bool, zero: bool, rounding: bool) -> FloatEnvironment {
        FloatEnvironment {
            flushes_subnormal_results: flush,
            zeroes_subnormal_operands: zero,
            not_rounding_to_nearest: rounding,
        }
    }

    /// The tests that change the MXCSR of a thread: x86-64 only, as the test functions of
    /// the shim (`eos_highs_test_set_float_mode`).
    #[cfg(target_arch = "x86_64")]
    mod float_mode {
        use super::{SolveError, environment, optimal};
        use crate::highs;
        use crate::linprog::{Options, Problem, linprog};
        use crate::sparse::CsrMatrix;
        use crate::worker;

        /// The MXCSR of the calling thread in mode `mode` of `eos_highs_test_set_float_mode`
        /// while it lives: the drop restores it, also when an assertion fails.
        struct FloatMode(u32);

        impl FloatMode {
            fn set(mode: u32) -> Self {
                Self(highs::set_test_float_mode(mode))
            }
        }

        impl Drop for FloatMode {
            fn drop(&mut self) {
                highs::restore_test_float_mode(self.0);
            }
        }

        #[test]
        fn a_solve_in_another_float_environment_is_refused() {
            // Modes of `eos_highs_test_set_float_mode`: flush to zero 1, denormals are zero 2,
            // rounding down 4, up 8, toward zero 12.
            let modes = [
                (1, Some(environment(true, false, false))),
                (2, Some(environment(false, true, false))),
                (3, Some(environment(true, true, false))),
                (4, Some(environment(false, false, true))),
                (8, Some(environment(false, false, true))),
                (12, Some(environment(false, false, true))),
                (0, None),
            ];
            for (mode, refused) in modes {
                let (model, _) = optimal(0.5);
                let outcome = worker::run(move || {
                    let float_mode = FloatMode::set(mode);
                    let outcome = highs::solve(&model, None);
                    drop(float_mode);
                    outcome
                })
                .expect("the solver thread runs the job");
                match refused {
                    Some(environment) => assert_eq!(
                        outcome,
                        Err(SolveError::FloatEnvironment(environment)),
                        "mode {mode}"
                    ),
                    None => assert!(outcome.is_ok(), "mode {mode}: {outcome:?}"),
                }
            }
            // The environment of the thread is restored: the next solve runs.
            let (model, _) = optimal(0.5);
            let outcome = worker::run(move || highs::solve(&model, None)).expect("a job");
            assert!(outcome.is_ok());
        }

        #[test]
        fn the_float_mode_of_the_caller_does_not_change_the_result() {
            // min x without rows: x is the lower bound, `upper.residual` is `upper - x`.
            // 1 - 0.1 rounds: 0x3feccccccccccccd to nearest, ...ccc rounded down or toward
            // zero. 1e-310 - 0 is subnormal: +0 when the result is flushed.
            let no_rows = CsrMatrix::from_entries(&[], 0, 1).expect("an empty matrix");
            let solve = |bounds: [f64; 2]| {
                let problem = Problem {
                    c: &[1.0],
                    a_ub: &no_rows,
                    b_ub: &[],
                    a_eq: &no_rows,
                    b_eq: &[],
                    bounds: &[bounds],
                };
                linprog(&problem, &Options::default()).expect("a solve")
            };
            let ordinary = solve([0.1, 1.0]);
            let small = solve([0.0, 1e-310]);
            let residual = |result: &crate::linprog::OptimizeResult| {
                result.upper.residual.as_ref().expect("a solution")[0].to_bits()
            };
            assert_eq!(residual(&ordinary), 0x3fec_cccc_cccc_cccd);
            assert_eq!(residual(&small), 1e-310_f64.to_bits());
            // Flush to zero 1, denormals are zero 2, rounding down 4, up 8, toward zero 12.
            for mode in [1, 2, 3, 4, 8, 12] {
                let (in_mode_ordinary, in_mode_small) = {
                    let _mode = FloatMode::set(mode);
                    (solve([0.1, 1.0]), solve([0.0, 1e-310]))
                };
                // `Debug` of an f64 prints the shortest text that reads back as its bits.
                assert_eq!(
                    format!("{in_mode_ordinary:?}"),
                    format!("{ordinary:?}"),
                    "mode {mode}"
                );
                assert_eq!(
                    residual(&in_mode_ordinary),
                    residual(&ordinary),
                    "mode {mode}"
                );
                assert_eq!(
                    format!("{in_mode_small:?}"),
                    format!("{small:?}"),
                    "mode {mode}"
                );
                assert_eq!(residual(&in_mode_small), residual(&small), "mode {mode}");
            }
        }
    }

    #[test]
    fn a_float_environment_error_becomes_a_runtime_error_that_says_what_differs() {
        let error =
            LinprogError::from(SolveError::FloatEnvironment(environment(true, true, false)));
        assert_eq!(
            error,
            LinprogError::FloatEnvironment(environment(true, true, false))
        );
        assert_eq!(error.python_type(), "RuntimeError");
        assert_eq!(
            error.to_string(),
            "the floating point environment of the solver thread is not the one of the \
             reference (subnormal results are flushed to zero, subnormal operands are read \
             as zero); HiGHS would return other bits. A binary linked with -ffast-math or \
             -Ofast flushes subnormals in every thread (see vendor/README.md of eos-linprog)"
        );
    }

    #[test]
    fn bounds_that_do_not_broadcast_against_x_raise_the_value_error_of_numpy() {
        // Two variables without rows, an optimal result with x = [0, 0], three pairs of
        // bounds: `x < bounds[:, 0] - tol` of `_check_result` raises in numpy.
        let model = Model {
            cost: vec![1.0, 1.0],
            col_lower: vec![0.0; 2],
            col_upper: vec![1.0; 2],
            row_lower: Vec::new(),
            row_upper: Vec::new(),
            matrix: CscMatrix {
                rows: 0,
                columns: 2,
                indptr: vec![0, 0, 0],
                indices: Vec::new(),
                data: Vec::new(),
            },
        };
        let wrapped = WrapperResult {
            model_status: 7,
            message: "Optimal".to_owned(),
            iterations: Some([0, 0, 0]),
            solution: Some(Solution {
                x: vec![0.0, 0.0],
                row_value: Vec::new(),
                row_dual: Vec::new(),
                marg_lower: vec![0.0; 2],
                marg_upper: vec![0.0; 2],
                fun: 0.0,
            }),
            time_limit_rejected: false,
        };
        let error = optimize_result(wrapped, &model, &[[0.0, 1.0]; 3], 0)
            .expect_err("2 values and 3 pairs do not broadcast");
        assert_eq!(
            error,
            LinprogError::Broadcast(BroadcastError { x: 2, bounds: 3 })
        );
        assert_eq!(error.python_type(), "ValueError");
        assert_eq!(
            error.to_string(),
            "operands could not be broadcast together with shapes (2,) (3,) "
        );
    }

    #[test]
    fn an_optimal_result_that_holds_its_rows_stays_optimal() {
        let (model, wrapped) = optimal(0.5);
        let result =
            optimize_result(wrapped, &model, &[[0.0, 10.0]], 1).expect("bounds that broadcast");
        assert_eq!(result.status, 0);
        assert!(result.success);
        assert_eq!(
            result.message,
            "Optimization terminated successfully. (HiGHS Status 7: Optimal)"
        );
    }
}
