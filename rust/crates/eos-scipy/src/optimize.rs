//! `scipy.optimize.least_squares` as the reference calls it: the trust region reflective
//! method (`method="trf"`) with bounds, a Jacobian of forward differences
//! (`jac="2-point"`) and the exact solver of the trust region (`tr_solver="exact"`).
//!
//! The port follows scipy 1.17.1 statement by statement: `least_squares` of
//! `scipy/optimize/_lsq/least_squares.py`, `trf_bounds` and `select_step` of `trf.py`, the
//! helpers of `common.py`, `approx_derivative` of `scipy/optimize/_numdiff.py` and the
//! cache of `VectorFunction` (`scipy/optimize/_differentiable_functions.py`). Every sum,
//! product of a matrix and singular value decomposition is the routine numpy or scipy
//! calls there ([`crate::openblas`], `dgesdd` of LAPACK), so the result has the bits of
//! scipy.
//!
//! That is needed, not a luxury: the Jacobian is a difference quotient with a step of
//! `1.5e-8`, so one last bit of a parameter changes its entries by about `1e-7` of their
//! size, and the next step with them. Measured on the fit of the room model of the
//! reference, one last bit of one singular value decomposition moves the fitted parameters
//! by up to `5.6e-4` of their size.
//!
//! Not ported, see [`least_squares`]: the other methods, losses and Jacobians, and the
//! problem without any bound, for which scipy runs another function (`trf_no_bounds`).
//!
//! A residual function may return another number of residuals from call to call. numpy
//! broadcasts one residual to many and raises for other numbers, and scipy goes on or
//! raises accordingly; the port does the same, see [`approx_derivative`] and
//! [`trf_bounds`].

use eos_numeric::{NdArray, PyException, np, py};

use crate::lapack;
use crate::openblas::{matrix_dot_vector, vector_dot_vector as dot};

/// `EPS` of scipy: `np.finfo(float).eps`.
const EPS: f64 = f64::EPSILON;

/// The relative step of the forward differences: `EPS ** 0.5`, which is exactly `2^-26`.
const RELATIVE_STEP: f64 = 1.490_116_119_384_765_6e-8;

/// The most parameters of a problem: the limit of the ported `dgesdd`.
pub const MAX_PARAMETERS: usize = lapack::MAX_COLUMNS;

/// One float for every parameter, or one float for each: an argument that scipy accepts
/// as a scalar or as an array of the shape of `x0`.
#[derive(Debug, Clone, PartialEq)]
pub enum PerParameter {
    /// A scalar, used for every parameter.
    Scalar(f64),
    /// An array of one dimension. Its length must be the number of parameters.
    Each(Vec<f64>),
}

impl PerParameter {
    /// Returns the values for `n` parameters, `None` for an array of another length.
    fn values(&self, n: usize) -> Option<Vec<f64>> {
        match self {
            Self::Scalar(value) => Some(vec![*value; n]),
            Self::Each(values) => (values.len() == n).then(|| values.clone()),
        }
    }
}

/// The argument `x_scale` of scipy.
#[derive(Debug, Clone, PartialEq)]
pub enum XScale {
    /// A scale for each parameter. `None` of scipy is `Scalar(1.0)`.
    Values(PerParameter),
    /// `"jac"`: the norms of the columns of the Jacobian.
    Jac,
}

/// The argument `loss` of scipy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loss {
    /// `"linear"`: the sum of squares.
    Linear,
    /// `"soft_l1"`: `2 * ((1 + z)**0.5 - 1)`.
    SoftL1,
}

/// The keyword arguments of `least_squares` that are ported. [`Options::default`] has the
/// defaults of scipy.
#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    /// The lower bounds, `bounds[0]`.
    pub lower: PerParameter,
    /// The upper bounds, `bounds[1]`.
    pub upper: PerParameter,
    /// `ftol`, `None` like in scipy switches the condition off.
    pub ftol: Option<f64>,
    /// `xtol`.
    pub xtol: Option<f64>,
    /// `gtol`.
    pub gtol: Option<f64>,
    /// `x_scale`.
    pub x_scale: XScale,
    /// `loss`.
    pub loss: Loss,
    /// `f_scale`, used by every loss but the linear one.
    pub f_scale: f64,
    /// `max_nfev`, `None` for 100 times the number of parameters.
    pub max_nfev: Option<i64>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            lower: PerParameter::Scalar(f64::NEG_INFINITY),
            upper: PerParameter::Scalar(f64::INFINITY),
            ftol: Some(1e-8),
            xtol: Some(1e-8),
            gtol: Some(1e-8),
            x_scale: XScale::Values(PerParameter::Scalar(1.0)),
            loss: Loss::Linear,
            f_scale: 1.0,
            max_nfev: None,
        }
    }
}

/// The fields of the `OptimizeResult` of `least_squares`.
#[derive(Debug, Clone, PartialEq)]
pub struct LeastSquaresResult {
    /// The solution.
    pub x: Vec<f64>,
    /// The value of the cost function at the solution.
    pub cost: f64,
    /// The residuals at the solution.
    pub fun: Vec<f64>,
    /// The Jacobian at the solution, residuals by parameters. With a loss other than the
    /// linear one it is the Jacobian scaled for that loss, like in scipy.
    pub jac: NdArray<f64>,
    /// The gradient of the cost function at the solution.
    pub grad: Vec<f64>,
    /// The first-order optimality measure: the largest magnitude of the scaled gradient.
    pub optimality: f64,
    /// For each parameter: -1 on its lower bound, 1 on its upper bound, else 0.
    pub active_mask: Vec<i8>,
    /// The number of evaluations of the residuals, those of the Jacobian not counted.
    pub nfev: usize,
    /// The number of Jacobians.
    pub njev: usize,
    /// The reason for the end: 0 `max_nfev` reached, 1 `gtol`, 2 `ftol`, 3 `xtol`, 4 both
    /// `ftol` and `xtol`.
    pub status: u8,
    /// The reason in the words of scipy.
    pub message: &'static str,
    /// `status > 0`.
    pub success: bool,
}

/// An exception of `least_squares`. `E` is the error of the function of the residuals.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeastSquaresError<E> {
    /// `max_nfev` is zero or negative.
    MaxNfev,
    /// A bound is an array of another length than `x0`.
    BoundsShape,
    /// A lower bound is not below its upper bound.
    BoundsOrder,
    /// `x0` is outside of the bounds, or has a NaN.
    InfeasibleStart,
    /// `x_scale` has a value that is not finite or not positive.
    XScale,
    /// `x_scale` is an array of another length than `x0`.
    XScaleShape,
    /// All three tolerances are below the machine epsilon.
    Tolerances,
    /// A residual at `x0` is NaN or infinite.
    ResidualsNotFinite,
    /// A Jacobian is not finite: the exception of `scipy.linalg.svd`.
    NotFinite,
    /// The singular value decomposition did not converge.
    SvdNotConverged,
    /// `intersect_trust_region` got a direction of zeros.
    ZeroDirection,
    /// `intersect_trust_region` got a point outside of the trust region.
    OutsideTrustRegion,
    /// `approx_derivative`: a point of a Jacobian is outside of the bounds. The start is,
    /// if it was moved to the middle of two bounds whose sum overflows.
    X0ViolatesBounds,
    /// `OverflowError`: `f_scale ** 2` is beyond the largest float (Python raises for
    /// `**` of its floats).
    FScaleOverflow,
    /// numpy cannot subtract the residuals of a point of a Jacobian from those of its
    /// base point: they are `left` and `right` residuals, both more than one.
    OperandsBroadcast {
        /// The number of residuals at the point next to the base point.
        left: usize,
        /// The number of residuals at the base point.
        right: usize,
    },
    /// numpy cannot store `from` residuals where `into` are expected, and `from` is not
    /// one.
    InputBroadcast {
        /// The number of residuals that were returned.
        from: usize,
        /// The number of residuals of the array they are stored into.
        into: usize,
    },
    /// numpy cannot scale one residual in place with the factors of `into` residuals (the
    /// loss `soft_l1` after an accepted step with one residual).
    OutputBroadcast {
        /// The number of residuals of the first call.
        into: usize,
    },
    /// Not an exception of scipy: the problem has no parameter. scipy computes there (with
    /// `trf_no_bounds`).
    NoParameters,
    /// Not an exception of scipy: the problem has more than [`MAX_PARAMETERS`]
    /// parameters. scipy computes there.
    TooManyParameters {
        /// The number of parameters.
        parameters: usize,
    },
    /// Not an exception of scipy: no parameter has a finite bound. scipy computes there
    /// (with `trf_no_bounds`).
    NoBounds,
    /// The function of the residuals failed.
    Residual(E),
}

impl<E: std::fmt::Display> std::fmt::Display for LeastSquaresError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::MaxNfev => "`max_nfev` must be None or positive integer.",
            Self::BoundsShape => "Inconsistent shapes between bounds and `x0`.",
            Self::BoundsOrder => "Each lower bound must be strictly less than each upper bound.",
            Self::InfeasibleStart => "Initial guess is outside of provided bounds",
            Self::XScale => "`x_scale` must be 'jac' or array_like with positive numbers.",
            Self::XScaleShape => "Inconsistent shapes between `x_scale` and `x0`.",
            Self::Tolerances => {
                "At least one of the tolerances must be higher than machine epsilon (2.22e-16)."
            }
            Self::ResidualsNotFinite => "Residuals are not finite in the initial point.",
            Self::NotFinite => "array must not contain infs or NaNs",
            Self::SvdNotConverged => "SVD did not converge",
            Self::ZeroDirection => "`s` is zero.",
            Self::OutsideTrustRegion => "`x` is not within the trust region.",
            Self::X0ViolatesBounds => "`x0` violates bound constraints.",
            Self::FScaleOverflow => "(34, 'Numerical result out of range')",
            Self::OperandsBroadcast { left, right } => {
                return write!(
                    f,
                    "operands could not be broadcast together with shapes ({left},) ({right},) "
                );
            }
            Self::InputBroadcast { from, into } => {
                return write!(
                    f,
                    "could not broadcast input array from shape ({from},) into shape ({into},)"
                );
            }
            Self::OutputBroadcast { into } => {
                return write!(
                    f,
                    "non-broadcastable output operand with shape (1,) doesn't match the \
                     broadcast shape ({into},)"
                );
            }
            Self::NoParameters => {
                "Not ported: least_squares without parameters (trf_no_bounds). scipy \
                 computes there."
            }
            Self::TooManyParameters { parameters } => {
                return write!(
                    f,
                    "Not ported: least_squares of {parameters} parameters, more than \
                     {MAX_PARAMETERS} (the singular value decomposition by divide and \
                     conquer). scipy computes there."
                );
            }
            Self::NoBounds => {
                "Not ported: least_squares without any finite bound (trf_no_bounds). scipy \
                 computes there."
            }
            Self::Residual(error) => return error.fmt(f),
        })
    }
}

impl<E: std::fmt::Debug + std::fmt::Display> std::error::Error for LeastSquaresError<E> {}

impl<E: PyException> PyException for LeastSquaresError<E> {
    fn class_name(&self) -> &'static str {
        match self {
            Self::SvdNotConverged => "LinAlgError",
            Self::FScaleOverflow => "OverflowError",
            Self::NoParameters | Self::TooManyParameters { .. } | Self::NoBounds => {
                "NotImplementedError"
            }
            Self::Residual(error) => error.class_name(),
            _ => "ValueError",
        }
    }
}

/// The two exceptions of [`intersect_trust_region`].
#[derive(Debug, Clone, Copy)]
enum TrustRegionError {
    /// `` `s` is zero. ``
    ZeroDirection,
    /// `` `x` is not within the trust region. ``
    Outside,
}

impl<E> From<TrustRegionError> for LeastSquaresError<E> {
    fn from(error: TrustRegionError) -> Self {
        match error {
            TrustRegionError::ZeroDirection => Self::ZeroDirection,
            TrustRegionError::Outside => Self::OutsideTrustRegion,
        }
    }
}

/// `TERMINATION_MESSAGES` of scipy for the states 0 to 4.
const TERMINATION_MESSAGES: [&str; 5] = [
    "The maximum number of function evaluations is exceeded.",
    "`gtol` termination condition is satisfied.",
    "`ftol` termination condition is satisfied.",
    "`xtol` termination condition is satisfied.",
    "Both `ftol` and `xtol` termination conditions are satisfied.",
];

/// `scipy.optimize.least_squares(fun, x0, bounds=(lower, upper), ...)` with the method
/// `trf`, the Jacobian `2-point` and the keyword arguments of [`Options`], with the bits of
/// scipy 1.17.1 (numpy with OpenBLAS in one thread, without AVX-512).
///
/// `fun` returns the residuals for a vector of parameters. It is called in the order of
/// scipy: at `x0`, for each column of each Jacobian, and at each tried step; a call scipy
/// spares because it has the value (`VectorFunction`) is spared here too. Its error ends
/// the run like an exception of `fun` in Python.
///
/// # Errors
///
/// [`LeastSquaresError`]: the exceptions of scipy for invalid arguments in the order of
/// scipy, for a start that the bounds move outside of themselves, for residuals that are
/// not finite at `x0`, for an `f_scale` whose square overflows, for a Jacobian that is
/// not finite (from `scipy.linalg.svd`), for numbers of residuals that numpy cannot
/// broadcast, and the error of `fun`.
///
/// Three errors are not exceptions of scipy, which computes a result there (their class
/// name is `NotImplementedError`): [`LeastSquaresError::NoParameters`],
/// [`LeastSquaresError::TooManyParameters`] and [`LeastSquaresError::NoBounds`]. They are
/// returned after the checks of the arguments and before `fun` is called.
pub fn least_squares<F, E>(
    mut fun: F,
    x0: &[f64],
    options: &Options,
) -> Result<LeastSquaresResult, LeastSquaresError<E>>
where
    F: FnMut(&[f64]) -> Result<Vec<f64>, E>,
{
    let n = x0.len();
    if options.max_nfev.is_some_and(|limit| limit <= 0) {
        return Err(LeastSquaresError::MaxNfev);
    }
    let (Some(lb), Some(ub)) = (options.lower.values(n), options.upper.values(n)) else {
        return Err(LeastSquaresError::BoundsShape);
    };
    if lb.iter().zip(&ub).any(|(lower, upper)| lower >= upper) {
        return Err(LeastSquaresError::BoundsOrder);
    }
    if !in_bounds(x0, &lb, &ub) {
        return Err(LeastSquaresError::InfeasibleStart);
    }
    let x_scale = match &options.x_scale {
        XScale::Jac => None,
        XScale::Values(values) => {
            let valid = |value: &f64| value.is_finite() && *value > 0.0;
            let all_valid = match values {
                PerParameter::Scalar(value) => valid(value),
                PerParameter::Each(values) => values.iter().all(valid),
            };
            if !all_valid {
                return Err(LeastSquaresError::XScale);
            }
            Some(values.values(n).ok_or(LeastSquaresError::XScaleShape)?)
        }
    };
    let ftol = options.ftol.unwrap_or(0.0);
    let xtol = options.xtol.unwrap_or(0.0);
    let gtol = options.gtol.unwrap_or(0.0);
    if ftol < EPS && xtol < EPS && gtol < EPS {
        return Err(LeastSquaresError::Tolerances);
    }
    if n == 0 {
        return Err(LeastSquaresError::NoParameters);
    }
    if n > MAX_PARAMETERS {
        return Err(LeastSquaresError::TooManyParameters { parameters: n });
    }
    if lb.iter().all(|&lower| lower == f64::NEG_INFINITY)
        && ub.iter().all(|&upper| upper == f64::INFINITY)
    {
        return Err(LeastSquaresError::NoBounds);
    }
    let x0 = make_strictly_feasible(x0, &lb, &ub, 1e-10);
    let max_nfev = match options.max_nfev {
        Some(limit) => usize::try_from(limit).expect("a positive limit"),
        None => n * 100,
    };

    // VectorFunction evaluates the residuals and the Jacobian before scipy looks at them.
    let mut function = VectorFunction::new(&mut fun, &x0, &lb, &ub)?;
    let f0 = function.f.clone();
    let jac0 = function.jac.clone();
    if !f0.iter().all(|value| value.is_finite()) {
        return Err(LeastSquaresError::ResidualsNotFinite);
    }
    // scipy computes the cost of the start here, only to print it: `f_scale ** 2` of a
    // Python float raises where numpy would return infinity.
    if options.loss == Loss::SoftL1 && py::pow_checked(options.f_scale, 2.0).is_err() {
        return Err(LeastSquaresError::FScaleOverflow);
    }
    let problem = Problem {
        lb: &lb,
        ub: &ub,
        ftol,
        xtol,
        gtol,
        max_nfev,
        x_scale: x_scale.as_deref(),
        loss: options.loss,
        f_scale: options.f_scale,
    };
    trf_bounds(&mut function, &x0, f0, jac0, &problem)
}

/// The arguments of [`trf_bounds`] that stay the same during a run.
struct Problem<'a> {
    lb: &'a [f64],
    ub: &'a [f64],
    ftol: f64,
    xtol: f64,
    gtol: f64,
    max_nfev: usize,
    /// `None` for `x_scale="jac"`.
    x_scale: Option<&'a [f64]>,
    loss: Loss,
    f_scale: f64,
}

/// `VectorFunction` of scipy for a Jacobian of forward differences: it keeps the last
/// point with its residuals and its Jacobian, and evaluates only what it does not have.
///
/// The Jacobian is stored by columns (one parameter after the other), like the array of
/// scipy, which is the transposed view of an array of the differences.
struct VectorFunction<'a, F> {
    fun: F,
    lb: &'a [f64],
    ub: &'a [f64],
    x: Vec<f64>,
    f: Vec<f64>,
    f_updated: bool,
    jac: Vec<f64>,
    jac_updated: bool,
}

impl<'a, F, E> VectorFunction<'a, F>
where
    F: FnMut(&[f64]) -> Result<Vec<f64>, E>,
{
    /// `VectorFunction.__init__`: the residuals and the Jacobian at `x0`.
    fn new(
        mut fun: F,
        x0: &[f64],
        lb: &'a [f64],
        ub: &'a [f64],
    ) -> Result<Self, LeastSquaresError<E>> {
        let f = fun(x0).map_err(LeastSquaresError::Residual)?;
        let jac = approx_derivative(&mut fun, x0, &f, lb, ub)?;
        Ok(Self {
            fun,
            lb,
            ub,
            x: x0.to_vec(),
            f,
            f_updated: true,
            jac,
            jac_updated: true,
        })
    }

    /// `_update_x`: a point that differs in a value (`np.array_equal`, so a NaN always
    /// differs and the two zeros do not) replaces the kept one.
    fn update_x(&mut self, x: &[f64]) {
        if x != self.x.as_slice() {
            self.x = x.to_vec();
            self.f_updated = false;
            self.jac_updated = false;
        }
    }

    /// `_update_fun`: the residuals at the kept point, however many they are.
    fn update_fun(&mut self) -> Result<(), LeastSquaresError<E>> {
        if !self.f_updated {
            self.f = (self.fun)(&self.x).map_err(LeastSquaresError::Residual)?;
            self.f_updated = true;
        }
        Ok(())
    }

    /// `VectorFunction.fun`: a copy of the residuals at `x`.
    fn fun(&mut self, x: &[f64]) -> Result<Vec<f64>, LeastSquaresError<E>> {
        self.update_x(x);
        self.update_fun()?;
        Ok(self.f.clone())
    }

    /// `VectorFunction.jac`: a copy of the Jacobian at `x`, with one row for each of the
    /// residuals at `x`.
    fn jac(&mut self, x: &[f64]) -> Result<Vec<f64>, LeastSquaresError<E>> {
        self.update_x(x);
        if !self.jac_updated {
            self.update_fun()?;
            self.jac = approx_derivative(&mut self.fun, &self.x, &self.f, self.lb, self.ub)?;
            self.jac_updated = true;
        }
        Ok(self.jac.clone())
    }
}

/// `approx_derivative(fun, x0, method="2-point", f0=f0, bounds=(lb, ub))`: the Jacobian of
/// forward differences, by columns, with one row for each residual of `f0`.
///
/// A point outside of its bounds raises before anything is evaluated
/// (`_numdiff.py`: `` `x0` violates bound constraints. ``); a NaN is not outside.
///
/// The step of a parameter is `EPS**0.5 * max(1, |x|)` with the sign of `x`. Next to a
/// bound `_adjust_scheme_to_bounds` turns it around, or shortens it to the larger of the
/// two distances to the bounds. The quotient uses the step that the floats really make,
/// `(x + h) - x`.
///
/// scipy evaluates the columns through `map`, one after the other, and subtracts `f0`
/// from each as it comes, with the broadcasting of numpy: one residual is subtracted
/// from, or subtracts, many, and two other numbers raise at once
/// ([`LeastSquaresError::OperandsBroadcast`]). The differences are stored after all
/// columns were evaluated, and one that is longer than `f0` raises only then
/// ([`LeastSquaresError::InputBroadcast`]).
fn approx_derivative<F, E>(
    fun: &mut F,
    x0: &[f64],
    f0: &[f64],
    lb: &[f64],
    ub: &[f64],
) -> Result<Vec<f64>, LeastSquaresError<E>>
where
    F: FnMut(&[f64]) -> Result<Vec<f64>, E>,
{
    let n = x0.len();
    let m = f0.len();
    if (0..n).any(|i| x0[i] < lb[i] || x0[i] > ub[i]) {
        return Err(LeastSquaresError::X0ViolatesBounds);
    }
    let mut h = vec![0.0; n];
    for i in 0..n {
        let sign_x0 = if x0[i] >= 0.0 { 1.0 } else { -1.0 };
        let step = RELATIVE_STEP * sign_x0 * np::maximum(1.0, x0[i].abs());
        h[i] = step;
        let lower_dist = x0[i] - lb[i];
        let upper_dist = ub[i] - x0[i];
        let x = x0[i] + step;
        let violated = x < lb[i] || x > ub[i];
        let fitting = step.abs() <= np::maximum(lower_dist, upper_dist);
        if violated && fitting {
            h[i] = -step;
        }
        // scipy divides both by `num_steps`, which is 1 for the forward difference.
        if upper_dist >= lower_dist && !fitting {
            h[i] = upper_dist;
        }
        if upper_dist < lower_dist && !fitting {
            h[i] = -lower_dist;
        }
    }
    let mut differences = Vec::with_capacity(n);
    for i in 0..n {
        let mut x1 = x0.to_vec();
        x1[i] = x0[i] + h[i];
        let f1 = fun(&x1).map_err(LeastSquaresError::Residual)?;
        // `f_eval - f0`
        let difference: Vec<f64> = if f1.len() == m {
            f1.iter().zip(f0).map(|(f1, f0)| f1 - f0).collect()
        } else if f1.len() == 1 {
            f0.iter().map(|f0| f1[0] - f0).collect()
        } else if m == 1 {
            f1.iter().map(|f1| f1 - f0[0]).collect()
        } else {
            return Err(LeastSquaresError::OperandsBroadcast {
                left: f1.len(),
                right: m,
            });
        };
        differences.push(difference);
    }
    // `J_transposed[i] = df / dx`
    let mut jac = vec![0.0; n * m];
    for (i, difference) in differences.iter().enumerate() {
        if difference.len() != m {
            return Err(LeastSquaresError::InputBroadcast {
                from: difference.len(),
                into: m,
            });
        }
        let dx = (x0[i] + h[i]) - x0[i];
        for row in 0..m {
            jac[i * m + row] = difference[row] / dx;
        }
    }
    Ok(jac)
}

/// `norm(x)` of numpy for a vector: the root of `x.dot(x)`.
fn norm(x: &[f64]) -> f64 {
    dot(x, x).sqrt()
}

/// `in_bounds`: every value is within its bounds. `false` with a NaN.
fn in_bounds(x: &[f64], lb: &[f64], ub: &[f64]) -> bool {
    (0..x.len()).all(|i| x[i] >= lb[i] && x[i] <= ub[i])
}

/// `np.nextafter(from, to)` for bounds, which are no NaN.
fn nextafter(from: f64, to: f64) -> f64 {
    if to > from {
        from.next_up()
    } else if to < from {
        from.next_down()
    } else {
        to
    }
}

/// `find_active_constraints`: -1 for a value on its lower bound, 1 on its upper bound, 0
/// else. With `rtol > 0` a value within `rtol * max(1, |bound|)` of a finite bound is on
/// it, if it is not nearer to the other bound.
fn find_active_constraints(x: &[f64], lb: &[f64], ub: &[f64], rtol: f64) -> Vec<i8> {
    (0..x.len())
        .map(|i| {
            if rtol == 0.0 {
                return if x[i] >= ub[i] {
                    1
                } else if x[i] <= lb[i] {
                    -1
                } else {
                    0
                };
            }
            let lower_dist = x[i] - lb[i];
            let upper_dist = ub[i] - x[i];
            let lower_threshold = rtol * np::maximum(1.0, lb[i].abs());
            let upper_threshold = rtol * np::maximum(1.0, ub[i].abs());
            let lower_active =
                lb[i].is_finite() && lower_dist <= np::minimum(upper_dist, lower_threshold);
            let upper_active =
                ub[i].is_finite() && upper_dist <= np::minimum(lower_dist, upper_threshold);
            if upper_active {
                1
            } else if lower_active {
                -1
            } else {
                0
            }
        })
        .collect()
}

/// `make_strictly_feasible`: moves the values on a bound into the interior, by
/// `rstep * max(1, |bound|)` or for `rstep = 0` to the next float. A value that is then
/// outside (bounds that are too close) goes to the middle of its bounds.
fn make_strictly_feasible(x: &[f64], lb: &[f64], ub: &[f64], rstep: f64) -> Vec<f64> {
    let active = find_active_constraints(x, lb, ub, rstep);
    (0..x.len())
        .map(|i| {
            let moved = match active[i] {
                -1 if rstep == 0.0 => nextafter(lb[i], ub[i]),
                -1 => lb[i] + rstep * np::maximum(1.0, lb[i].abs()),
                1 if rstep == 0.0 => nextafter(ub[i], lb[i]),
                1 => ub[i] - rstep * np::maximum(1.0, ub[i].abs()),
                _ => x[i],
            };
            if moved < lb[i] || moved > ub[i] {
                0.5 * (lb[i] + ub[i])
            } else {
                moved
            }
        })
        .collect()
}

/// `CL_scaling_vector`: the scaling of Coleman and Li and its derivative, `(v, dv)`.
fn cl_scaling_vector(x: &[f64], g: &[f64], lb: &[f64], ub: &[f64]) -> (Vec<f64>, Vec<f64>) {
    let n = x.len();
    let mut v = vec![1.0; n];
    let mut dv = vec![0.0; n];
    for i in 0..n {
        if g[i] < 0.0 && ub[i].is_finite() {
            v[i] = ub[i] - x[i];
            dv[i] = -1.0;
        }
        if g[i] > 0.0 && lb[i].is_finite() {
            v[i] = x[i] - lb[i];
            dv[i] = 1.0;
        }
    }
    (v, dv)
}

/// `step_size_to_bound`: the step along `s` to the nearest bound, and for each parameter
/// whether its bound is the one that is hit.
fn step_size_to_bound(x: &[f64], s: &[f64], lb: &[f64], ub: &[f64]) -> (f64, Vec<bool>) {
    let steps: Vec<f64> = (0..x.len())
        .map(|i| {
            if s[i] == 0.0 {
                f64::INFINITY
            } else {
                np::maximum((lb[i] - x[i]) / s[i], (ub[i] - x[i]) / s[i])
            }
        })
        .collect();
    let min_step = np::min(&steps).expect("at least one parameter");
    let hits = (0..x.len())
        .map(|i| steps[i] == min_step && s[i] != 0.0)
        .collect();
    (min_step, hits)
}

/// `intersect_trust_region`: the larger `t` with `|x + t s| = delta`.
fn intersect_trust_region(x: &[f64], s: &[f64], delta: f64) -> Result<f64, TrustRegionError> {
    let a = dot(s, s);
    if a == 0.0 {
        return Err(TrustRegionError::ZeroDirection);
    }
    let b = dot(x, s);
    let c = dot(x, x) - py::pow(delta, 2.0);
    if c > 0.0 {
        return Err(TrustRegionError::Outside);
    }
    let d = (b * b - a * c).sqrt();
    let q = -(b + d.copysign(b));
    let t1 = q / a;
    let t2 = c / q;
    // `<=` would give the same: the roots are equal only as the same zero, or one is NaN.
    Ok(if t1 < t2 { t2 } else { t1 })
}

/// The scaled Jacobian `J_h` of one iteration, by rows, with what the quadratic model
/// needs of it.
struct Model<'a> {
    j_h: &'a [f64],
    m: usize,
    n: usize,
    diag_h: &'a [f64],
    g_h: &'a [f64],
}

impl Model<'_> {
    /// `J_h.dot(s)`.
    fn j_dot(&self, s: &[f64]) -> Vec<f64> {
        matrix_dot_vector(self.j_h, self.m, self.n, s)
    }

    /// `np.dot(a * diag_h, b)`.
    fn diag_dot(&self, a: &[f64], b: &[f64]) -> f64 {
        let scaled: Vec<f64> = a
            .iter()
            .zip(self.diag_h)
            .map(|(a, diag)| a * diag)
            .collect();
        dot(&scaled, b)
    }

    /// `evaluate_quadratic(J_h, g_h, s, diag=diag_h)`: the value of the model at `s`.
    fn evaluate_quadratic(&self, s: &[f64]) -> f64 {
        let js = self.j_dot(s);
        let mut q = dot(&js, &js);
        q += self.diag_dot(s, s);
        let l = dot(s, self.g_h);
        0.5 * q + l
    }

    /// `build_quadratic_1d(J_h, g_h, s, diag=diag_h, s0=s0)`: the model along the line
    /// `s0 + t s` as `a t^2 + b t + c`.
    fn build_quadratic_1d(&self, s: &[f64], s0: Option<&[f64]>) -> (f64, f64, f64) {
        let v = self.j_dot(s);
        let mut a = dot(&v, &v);
        a += self.diag_dot(s, s);
        a *= 0.5;
        let mut b = dot(self.g_h, s);
        let Some(s0) = s0 else {
            return (a, b, 0.0);
        };
        let u = self.j_dot(s0);
        b += dot(&u, &v);
        let mut c = 0.5 * dot(&u, &u) + dot(self.g_h, s0);
        b += self.diag_dot(s0, s);
        c += 0.5 * self.diag_dot(s0, s0);
        (a, b, c)
    }
}

/// `minimize_quadratic_1d`: the minimum of `a t^2 + b t + c` on `[lb, ub]` as `(t, y)`,
/// the first of equal values among the two ends and the extremum (`np.argmin`).
fn minimize_quadratic_1d(a: f64, b: f64, lb: f64, ub: f64, c: f64) -> (f64, f64) {
    let mut t = vec![lb, ub];
    if a != 0.0 {
        let extremum = -0.5 * b / a;
        // `<=` would give the same: an extremum on an end is that end a second time, and
        // the first of equal values is taken.
        if lb < extremum && extremum < ub {
            t.push(extremum);
        }
    }
    let y: Vec<f64> = t.iter().map(|&t| t * (a * t + b) + c).collect();
    let mut min_index = 0;
    if !y[0].is_nan() {
        for index in 1..y.len() {
            // `!(a >= b)` like numpy: a NaN is the minimum, and ends the search.
            #[expect(
                clippy::neg_cmp_op_on_partial_ord,
                reason = "the comparison of numpy's argmin"
            )]
            if !(y[index] >= y[min_index]) {
                min_index = index;
                if y[index].is_nan() {
                    break;
                }
            }
        }
    }
    (t[min_index], y[min_index])
}

/// `select_step`: the step within the bounds and the trust region. Returns
/// `(step, step_h, predicted_reduction)`.
///
/// If the step `p` of the trust region leaves the bounds, the best of three is taken: `p`
/// shortened to the bound, its reflection at the bound, and a step against the gradient.
#[expect(
    clippy::too_many_arguments,
    reason = "the argument list of the function of scipy"
)]
fn select_step(
    x: &[f64],
    model: &Model<'_>,
    mut p: Vec<f64>,
    mut p_h: Vec<f64>,
    d: &[f64],
    delta: f64,
    lb: &[f64],
    ub: &[f64],
    theta: f64,
) -> Result<(Vec<f64>, Vec<f64>, f64), TrustRegionError> {
    let n = x.len();
    let moved: Vec<f64> = (0..n).map(|i| x[i] + p[i]).collect();
    if in_bounds(&moved, lb, ub) {
        let p_value = model.evaluate_quadratic(&p_h);
        return Ok((p, p_h, -p_value));
    }
    let (p_stride, hits) = step_size_to_bound(x, &p, lb, ub);

    // The reflected direction.
    let mut r_h = p_h.clone();
    for i in 0..n {
        if hits[i] {
            r_h[i] *= -1.0;
        }
    }
    let mut r: Vec<f64> = (0..n).map(|i| d[i] * r_h[i]).collect();

    // Restrict the step of the trust region so that it hits the bound.
    for i in 0..n {
        p[i] *= p_stride;
        p_h[i] *= p_stride;
    }
    let x_on_bound: Vec<f64> = (0..n).map(|i| x[i] + p[i]).collect();

    // The reflected direction first crosses the bounds or the trust region.
    let to_tr = intersect_trust_region(&p_h, &r_h, delta)?;
    let (to_bound, _) = step_size_to_bound(&x_on_bound, &r, lb, ub);
    let r_stride = py::min(to_bound, to_tr);
    let (r_stride_l, r_stride_u) = if r_stride > 0.0 {
        let lower = (1.0 - theta) * p_stride / r_stride;
        let upper = if r_stride == to_bound {
            theta * to_bound
        } else {
            to_tr
        };
        (lower, upper)
    } else {
        (0.0, -1.0)
    };
    let r_value = if r_stride_l <= r_stride_u {
        let (a, b, c) = model.build_quadratic_1d(&r_h, Some(&p_h));
        let (r_stride, r_value) = minimize_quadratic_1d(a, b, r_stride_l, r_stride_u, c);
        for i in 0..n {
            r_h[i] *= r_stride;
            r_h[i] += p_h[i];
            r[i] = r_h[i] * d[i];
        }
        r_value
    } else {
        f64::INFINITY
    };

    // The step of the trust region, a little inside of the bounds.
    for i in 0..n {
        p[i] *= theta;
        p_h[i] *= theta;
    }
    let p_value = model.evaluate_quadratic(&p_h);

    // The step against the gradient.
    let mut ag_h: Vec<f64> = model.g_h.iter().map(|value| -value).collect();
    let mut ag: Vec<f64> = (0..n).map(|i| d[i] * ag_h[i]).collect();
    let to_tr = delta / norm(&ag_h);
    let (to_bound, _) = step_size_to_bound(x, &ag, lb, ub);
    let ag_stride = if to_bound < to_tr {
        theta * to_bound
    } else {
        to_tr
    };
    let (a, b, _) = model.build_quadratic_1d(&ag_h, None);
    let (ag_stride, ag_value) = minimize_quadratic_1d(a, b, 0.0, ag_stride, 0.0);
    for i in 0..n {
        ag_h[i] *= ag_stride;
        ag[i] *= ag_stride;
    }

    Ok(if p_value < r_value && p_value < ag_value {
        (p, p_h, -p_value)
    } else if r_value < p_value && r_value < ag_value {
        (r, r_h, -r_value)
    } else {
        (ag, ag_h, -ag_value)
    })
}

/// `solve_lsq_trust_region`: the step `p` of the least-squares problem within the trust
/// region, from the singular value decomposition, and the Levenberg-Marquardt parameter
/// `alpha` it ends with.
///
/// `vt` is the factor of LAPACK by columns, so `V.dot(x)` of scipy (`V = vt.T` in C order)
/// is a product of numpy on that memory.
fn solve_lsq_trust_region(
    n: usize,
    m: usize,
    uf: &[f64],
    s: &[f64],
    vt: &[f64],
    delta: f64,
    initial_alpha: f64,
) -> (Vec<f64>, f64) {
    let v_dot = |x: &[f64]| matrix_dot_vector(vt, n, n, x);
    // "norm of the regularized least-squares solution minus delta" and its derivative.
    let phi_and_derivative = |alpha: f64, suf: &[f64]| {
        let denom: Vec<f64> = s.iter().map(|s| s * s + alpha).collect();
        let quotient: Vec<f64> = suf
            .iter()
            .zip(&denom)
            .map(|(suf, denom)| suf / denom)
            .collect();
        let p_norm = norm(&quotient);
        let phi = p_norm - delta;
        let terms: Vec<f64> = suf
            .iter()
            .zip(&denom)
            .map(|(suf, denom)| suf * suf / np::power(*denom, 3.0))
            .collect();
        let phi_prime = -np::sum(&terms) / p_norm;
        (phi, phi_prime)
    };
    let suf: Vec<f64> = s.iter().zip(uf).map(|(s, uf)| s * uf).collect();
    let full_rank = if m >= n {
        let threshold = EPS * m as f64 * s[0];
        s[n - 1] > threshold
    } else {
        false
    };
    if full_rank {
        let quotient: Vec<f64> = uf.iter().zip(s).map(|(uf, s)| uf / s).collect();
        let p: Vec<f64> = v_dot(&quotient).iter().map(|value| -value).collect();
        if norm(&p) <= delta {
            return (p, 0.0);
        }
    }
    let mut alpha_upper = norm(&suf) / delta;
    let mut alpha_lower = if full_rank {
        let (phi, phi_prime) = phi_and_derivative(0.0, &suf);
        -phi / phi_prime
    } else {
        0.0
    };
    let restart = |lower: f64, upper: f64| py::max(0.001 * upper, py::pow(lower * upper, 0.5));
    let mut alpha = if !full_rank && initial_alpha == 0.0 {
        restart(alpha_lower, alpha_upper)
    } else {
        initial_alpha
    };
    for _ in 0..10 {
        if alpha < alpha_lower || alpha > alpha_upper {
            alpha = restart(alpha_lower, alpha_upper);
        }
        let (phi, phi_prime) = phi_and_derivative(alpha, &suf);
        // `<=` would give the same: with `phi == 0` the loop ends below before
        // `alpha_upper` is read again (for `delta == 0` every value is NaN from here on).
        if phi < 0.0 {
            alpha_upper = alpha;
        }
        let ratio = phi / phi_prime;
        alpha_lower = py::max(alpha_lower, alpha - ratio);
        alpha -= (phi + delta) * ratio / delta;
        if phi.abs() < 0.01 * delta {
            break;
        }
    }
    let quotient: Vec<f64> = suf
        .iter()
        .zip(s)
        .map(|(suf, s)| suf / (s * s + alpha))
        .collect();
    let mut p: Vec<f64> = v_dot(&quotient).iter().map(|value| -value).collect();
    // Make the norm of p equal to delta; p is changed only slightly.
    let factor = delta / norm(&p);
    for value in &mut p {
        *value *= factor;
    }
    (p, alpha)
}

/// `update_tr_radius`: the new radius of the trust region and the ratio of the actual to
/// the predicted reduction.
fn update_tr_radius(
    delta: f64,
    actual_reduction: f64,
    predicted_reduction: f64,
    step_norm: f64,
    bound_hit: bool,
) -> (f64, f64) {
    let ratio = if predicted_reduction > 0.0 {
        actual_reduction / predicted_reduction
    } else if predicted_reduction == actual_reduction && actual_reduction == 0.0 {
        1.0
    } else {
        0.0
    };
    let delta = if ratio < 0.25 {
        0.25 * step_norm
    } else if ratio > 0.75 && bound_hit {
        delta * 2.0
    } else {
        delta
    };
    (delta, ratio)
}

/// `check_termination`: the state for a satisfied `ftol` (2), `xtol` (3) or both (4).
fn check_termination(
    d_f: f64,
    f: f64,
    dx_norm: f64,
    x_norm: f64,
    ratio: f64,
    ftol: f64,
    xtol: f64,
) -> Option<u8> {
    let ftol_satisfied = d_f < ftol * f && ratio > 0.25;
    let xtol_satisfied = dx_norm < xtol * (xtol + x_norm);
    match (ftol_satisfied, xtol_satisfied) {
        (true, true) => Some(4),
        (true, false) => Some(2),
        (false, true) => Some(3),
        (false, false) => None,
    }
}

/// The three rows of `rho` of a loss: its value and its first two derivatives, already
/// scaled with `f_scale`.
struct Rho {
    value: Vec<f64>,
    first: Vec<f64>,
    second: Vec<f64>,
}

/// `loss_function(f)` for `soft_l1`: `rho(z)` of `z = (f / f_scale)**2` with its
/// derivatives.
fn soft_l1(f: &[f64], f_scale: f64) -> Rho {
    let square = py::pow(f_scale, 2.0);
    let t: Vec<f64> = f
        .iter()
        .map(|f| 1.0 + np::power(f / f_scale, 2.0))
        .collect();
    Rho {
        value: t
            .iter()
            .map(|&t| 2.0 * (np::power(t, 0.5) - 1.0) * square)
            .collect(),
        first: t.iter().map(|&t| np::power(t, -0.5)).collect(),
        second: t
            .iter()
            .map(|&t| -0.5 * np::power(t, -1.5) / square)
            .collect(),
    }
}

/// `loss_function(f, cost_only=True)` for `soft_l1` and as many residuals as the first
/// call returned. The factor `f_scale**2` multiplies the sum here and each value in
/// [`soft_l1`], so the two costs of one `f` can differ in the last bit.
fn soft_l1_cost(f: &[f64], f_scale: f64) -> f64 {
    let values: Vec<f64> = f
        .iter()
        .map(|f| 2.0 * (np::power(1.0 + np::power(f / f_scale, 2.0), 0.5) - 1.0))
        .collect();
    0.5 * py::pow(f_scale, 2.0) * np::sum(&values)
}

/// `scale_for_robust_loss_function`: scales the Jacobian (by columns, `m` rows) and the
/// residuals so that the Gauss-Newton step of the scaled problem is the one of the loss.
fn scale_for_robust_loss_function(jac: &mut [f64], f: &mut [f64], rho: &Rho) {
    let m = f.len();
    let mut j_scale = vec![0.0; m];
    for row in 0..m {
        let scale = rho.first[row] + 2.0 * rho.second[row] * np::power(f[row], 2.0);
        // `<=` would give the same: it replaces EPS by EPS.
        j_scale[row] = if scale < EPS { EPS } else { scale }.sqrt();
        f[row] *= rho.first[row] / j_scale[row];
    }
    if m > 0 {
        for column in jac.chunks_exact_mut(m) {
            for (value, scale) in column.iter_mut().zip(&j_scale) {
                *value *= scale;
            }
        }
    }
}

/// `compute_grad`: `J.T.dot(f)`. `J.T` is an array in C order, see [`VectorFunction`].
///
/// For one residual numpy does not call `dgemv`: the gradient of one parameter is the
/// plain product, and the one of several parameters is `daxpy` into zeros, which gives
/// `+0.0` for a product of `-0.0` and zeros for a residual of 0 whatever the Jacobian
/// holds (also NaN).
fn compute_grad(jac: &[f64], m: usize, n: usize, f: &[f64]) -> Vec<f64> {
    matrix_dot_vector(jac, n, m, f)
}

/// `compute_jac_scale`: `(scale, scale_inv)` from the norms of the columns of the
/// Jacobian, which never get smaller from one Jacobian to the next.
///
/// The array of scipy is in Fortran order, so numpy adds the squares of a column with its
/// pairwise sum.
fn compute_jac_scale(jac: &[f64], m: usize, n: usize, old: Option<&[f64]>) -> (Vec<f64>, Vec<f64>) {
    let mut scale_inv = Vec::with_capacity(n);
    for column in 0..n {
        let squares: Vec<f64> = jac[column * m..(column + 1) * m]
            .iter()
            .map(|value| value * value)
            .collect();
        let norm = np::sum(&squares).sqrt();
        scale_inv.push(match old {
            None if norm == 0.0 => 1.0,
            None => norm,
            Some(old) => np::maximum(norm, old[column]),
        });
    }
    let scale = scale_inv.iter().map(|value| 1.0 / value).collect();
    (scale, scale_inv)
}

/// The cost of the residuals `f` of a tried step, for a problem whose first call
/// returned `m` residuals.
///
/// The linear loss takes any number of residuals. `soft_l1` stores `rho` into an array of
/// `m` values: one residual fills it, and another number raises.
fn cost_of<E>(f: &[f64], problem: &Problem<'_>, m: usize) -> Result<f64, LeastSquaresError<E>> {
    match problem.loss {
        Loss::Linear => Ok(0.5 * dot(f, f)),
        Loss::SoftL1 if f.len() == m => Ok(soft_l1_cost(f, problem.f_scale)),
        Loss::SoftL1 if f.len() == 1 => Ok(soft_l1_cost(&vec![f[0]; m], problem.f_scale)),
        Loss::SoftL1 => Err(LeastSquaresError::InputBroadcast {
            from: f.len(),
            into: m,
        }),
    }
}

/// `trf_bounds` of scipy with `tr_solver="exact"`.
///
/// `jac` is the Jacobian by columns. Each iteration scales the problem with the distances
/// to the bounds (Coleman and Li), decomposes the scaled Jacobian with a block for the
/// bounds below it, and tries steps of a shrinking trust region until the cost gets
/// smaller.
///
/// `m` is the number of residuals of the first call, for which scipy allocates its
/// arrays. An accepted step with another number of residuals becomes the point of the
/// next Jacobian, which then has that many rows. The run can end there with a result of
/// the new number. Else the next iteration stores the residuals and the Jacobian into
/// the arrays of `m` rows: one residual is repeated in every row, another number raises.
fn trf_bounds<F, E>(
    function: &mut VectorFunction<'_, F>,
    x0: &[f64],
    f0: Vec<f64>,
    jac0: Vec<f64>,
    problem: &Problem<'_>,
) -> Result<LeastSquaresResult, LeastSquaresError<E>>
where
    F: FnMut(&[f64]) -> Result<Vec<f64>, E>,
{
    let (lb, ub) = (problem.lb, problem.ub);
    let n = x0.len();
    let m = f0.len();
    let mut x = x0.to_vec();
    let mut f = f0;
    let mut f_true = f.clone();
    let mut nfev = 1;
    let mut jac = jac0;
    let mut njev = 1;

    let mut cost;
    match problem.loss {
        Loss::Linear => cost = 0.5 * dot(&f, &f),
        Loss::SoftL1 => {
            let rho = soft_l1(&f, problem.f_scale);
            cost = 0.5 * np::sum(&rho.value);
            scale_for_robust_loss_function(&mut jac, &mut f, &rho);
        }
    }
    let mut g = compute_grad(&jac, m, n, &f);

    let (mut scale, mut scale_inv) = match problem.x_scale {
        None => compute_jac_scale(&jac, m, n, None),
        Some(x_scale) => (
            x_scale.to_vec(),
            x_scale.iter().map(|value| 1.0 / value).collect(),
        ),
    };

    let (mut v, mut dv) = cl_scaling_vector(&x, &g, lb, ub);
    for i in 0..n {
        if dv[i] != 0.0 {
            v[i] *= scale_inv[i];
        }
    }
    let scaled_x0: Vec<f64> = (0..n).map(|i| x0[i] * scale_inv[i] / v[i].sqrt()).collect();
    let mut delta = norm(&scaled_x0);
    if delta == 0.0 {
        delta = 1.0;
    }

    let rows = m + n;
    let mut f_augmented = vec![0.0; rows];
    let mut alpha = 0.0;
    let mut termination_status = None;
    let mut g_norm;

    loop {
        (v, dv) = cl_scaling_vector(&x, &g, lb, ub);
        let scaled_g: Vec<f64> = (0..n).map(|i| (g[i] * v[i]).abs()).collect();
        g_norm = np::max(&scaled_g).expect("at least one parameter");
        if g_norm < problem.gtol {
            termination_status = Some(1);
        }
        if termination_status.is_some() || nfev == problem.max_nfev {
            break;
        }

        // The variables of the scaled problem are x_h = x / d.
        for i in 0..n {
            if dv[i] != 0.0 {
                v[i] *= scale_inv[i];
            }
        }
        let d: Vec<f64> = (0..n).map(|i| v[i].sqrt() * scale[i]).collect();
        let diag_h: Vec<f64> = (0..n).map(|i| g[i] * dv[i] * scale[i]).collect();
        let g_h: Vec<f64> = (0..n).map(|i| d[i] * g[i]).collect();

        // `f_augmented[:m] = f` and `J_augmented[:m] = J * d`: one residual fills all rows.
        let count = f.len();
        if count != m && count != 1 {
            return Err(LeastSquaresError::InputBroadcast {
                from: count,
                into: m,
            });
        }
        let source = |row: usize| if count == m { row } else { 0 };
        for row in 0..m {
            f_augmented[row] = f[source(row)];
        }
        // J_h by rows for the products of numpy, J_augmented by columns for LAPACK.
        let mut j_h = vec![0.0; m * n];
        let mut j_augmented = vec![0.0; rows * n];
        for column in 0..n {
            for row in 0..m {
                let value = jac[column * count + source(row)] * d[column];
                j_h[row * n + column] = value;
                j_augmented[row + rows * column] = value;
            }
            j_augmented[m + column + rows * column] = diag_h[column].sqrt();
        }
        if !j_augmented.iter().all(|value| value.is_finite()) {
            return Err(LeastSquaresError::NotFinite);
        }
        let factors = lapack::dgesdd(rows, n, &mut j_augmented)
            .map_err(|_| LeastSquaresError::SvdNotConverged)?;
        // U.T.dot(f_augmented): U.T is in C order on the columns of U.
        let uf = matrix_dot_vector(&factors.u, n, rows, &f_augmented);
        let model = Model {
            j_h: &j_h,
            m,
            n,
            diag_h: &diag_h,
            g_h: &g_h,
        };

        let theta = py::max(0.995, 1.0 - g_norm);
        let mut actual_reduction = -1.0;
        let mut accepted = None;
        while actual_reduction <= 0.0 && nfev < problem.max_nfev {
            let (p_h, new_alpha) =
                solve_lsq_trust_region(n, m, &uf, &factors.s, &factors.vt, delta, alpha);
            alpha = new_alpha;
            let p: Vec<f64> = (0..n).map(|i| d[i] * p_h[i]).collect();
            let (step, step_h, predicted_reduction) =
                select_step(&x, &model, p, p_h, &d, delta, lb, ub, theta)?;
            let moved: Vec<f64> = (0..n).map(|i| x[i] + step[i]).collect();
            let x_new = make_strictly_feasible(&moved, lb, ub, 0.0);
            let f_new = function.fun(&x_new)?;
            nfev += 1;

            let step_h_norm = norm(&step_h);
            if !f_new.iter().all(|value| value.is_finite()) {
                delta = 0.25 * step_h_norm;
                continue;
            }
            let cost_new = cost_of(&f_new, problem, m)?;
            actual_reduction = cost - cost_new;
            let (delta_new, ratio) = update_tr_radius(
                delta,
                actual_reduction,
                predicted_reduction,
                step_h_norm,
                step_h_norm > 0.95 * delta,
            );
            let step_norm = norm(&step);
            termination_status = check_termination(
                actual_reduction,
                cost,
                step_norm,
                norm(&x),
                ratio,
                problem.ftol,
                problem.xtol,
            );
            accepted = Some((x_new, f_new, cost_new));
            if termination_status.is_some() {
                break;
            }
            alpha *= delta / delta_new;
            delta = delta_new;
        }

        if actual_reduction > 0.0 {
            let (x_new, f_new, cost_new) = accepted.expect("a step that reduced the cost");
            x = x_new;
            f = f_new;
            f_true.clone_from(&f);
            cost = cost_new;
            jac = function.jac(&x)?;
            njev += 1;
            let count = f.len();
            if problem.loss == Loss::SoftL1 {
                // `rho` has `m` values. The cost of this step was computed, so another
                // number of residuals is one residual: `f *= rho[1] / J_scale` cannot
                // store `m` values in it.
                if count != m {
                    return Err(LeastSquaresError::OutputBroadcast { into: m });
                }
                let rho = soft_l1(&f, problem.f_scale);
                scale_for_robust_loss_function(&mut jac, &mut f, &rho);
            }
            g = compute_grad(&jac, count, n, &f);
            if problem.x_scale.is_none() {
                (scale, scale_inv) = compute_jac_scale(&jac, count, n, Some(&scale_inv));
            }
        }
    }

    let status = termination_status.unwrap_or(0);
    // The Jacobian has a row for each residual of the last accepted point.
    let count = f.len();
    let mut jac_by_rows = vec![0.0; count * n];
    for column in 0..n {
        for row in 0..count {
            jac_by_rows[row * n + column] = jac[column * count + row];
        }
    }
    Ok(LeastSquaresResult {
        active_mask: find_active_constraints(&x, lb, ub, problem.xtol),
        x,
        cost,
        fun: f_true,
        jac: NdArray::from_vec(&[count, n], jac_by_rows).expect("the shape of the Jacobian"),
        grad: g,
        optimality: g_norm,
        nfev,
        njev,
        status,
        message: TERMINATION_MESSAGES[usize::from(status)],
        success: status > 0,
    })
}

/// The replays of the golden cases of the private helpers (`scipy/optimize/select_step`
/// and the others). The file is below `tests/`, where the case names of all crates are.
#[cfg(test)]
#[path = "../tests/private/optimize.rs"]
mod golden;
