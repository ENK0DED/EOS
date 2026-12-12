//! `scipy.optimize.minimize(method="L-BFGS-B")` without a gradient.
//!
//! Port of the driver `scipy/optimize/_lbfgsb_py.py:_minimize_lbfgsb` of scipy 1.17.1 and
//! of what it uses of `_differentiable_functions.py:ScalarFunction`: the function is
//! differentiated with [`crate::numdiff::approx_derivative`], and its value and gradient
//! are cached for the last point. Golden cases: `holtwinters/scipy/minimize_lbfgsb`.
//!
//! Variables fixed by equal bounds are taken out of the problem as `minimize` does
//! (`_minimize.py:minimize`, `_optimize_result_for_equal_bounds`, `_Remove_From_Func`,
//! `_add_to_array`).
//!
//! Not ported: a gradient of the caller, the options `disp` and `iprint`, options of
//! other types than here (`eps` as an array; scipy refuses a `maxls` beyond 32 bits and a
//! negative `maxcor` with errors of its C interface), and more than 10 corrections
//! ([`crate::error::NotPorted::Maxcor`]).

use crate::error::{Error, Infinity, KeyError, ValueError};
use crate::lbfgsb::{Lbfgsb, Message, Task};
use crate::numdiff::approx_derivative;

/// The options of `_minimize_lbfgsb`, with scipy's defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Number of corrections kept for the limited memory matrix. 0 is an error of the C
    /// code (`ERROR: M <= 0`), above 10 is not ported ([`crate::error::NotPorted`]).
    pub maxcor: usize,
    /// Stop when `(f_k - f_{k+1}) / max(|f_k|, |f_{k+1}|, 1) <= ftol`.
    pub ftol: f64,
    /// Stop when the largest component of the projected gradient is at most this.
    pub gtol: f64,
    /// Absolute step of the finite-difference gradient.
    pub eps: f64,
    /// Stop after an iteration that brought the function evaluations above this. A
    /// negative value of scipy acts like 0.
    pub maxfun: usize,
    /// Most iterations; the first one always runs. A negative value of scipy acts like 0.
    pub maxiter: usize,
    /// Most steps of a line search; scipy refuses values below 1.
    pub maxls: i32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            maxcor: 10,
            ftol: 2.220_446_049_250_313e-9,
            gtol: 1e-5,
            eps: 1e-8,
            maxfun: 15000,
            maxiter: 15000,
            maxls: 20,
        }
    }
}

/// The fields of scipy's `OptimizeResult` that do not depend on the inverse Hessian.
///
/// When all variables are fixed by their bounds, scipy does not minimize and its result
/// has no `jac`, `nit` and `status`: those are `None` then, and only then.
#[derive(Clone, Debug, PartialEq)]
pub struct OptimizeResult {
    /// The solution.
    pub x: Vec<f64>,
    /// The function value of the last evaluation. After a failed line search this is not
    /// the value at `x`: scipy restores `x` and `jac` but not the value.
    pub fun: f64,
    /// The finite-difference gradient that belongs to `x`, NaN for a fixed variable.
    pub jac: Option<Vec<f64>>,
    /// Number of function evaluations, those of the gradients included.
    pub nfev: usize,
    /// Number of iterations.
    pub nit: Option<usize>,
    /// 0 for convergence, 1 for the limit of evaluations or iterations, 2 otherwise.
    pub status: Option<i32>,
    /// Why the minimizer stopped.
    pub message: String,
    /// Whether the minimizer converged (all variables fixed count as converged).
    pub success: bool,
}

/// Returns `np.clip(x, low, high)` for one element of arrays of bounds: the loop of numpy
/// for bounds that are not the same for every element (`_NPY_CLIP` in `clip.cpp`). Unlike
/// the loop for scalar bounds ([`eos_numeric::np::clip`]) it returns the bound for a value
/// equal to it, so a zero takes the sign of a bound that is a zero.
fn clip_to_array_bounds(x: f64, low: f64, high: f64) -> f64 {
    let raised = if x.is_nan() || x > low { x } else { low };
    if raised.is_nan() || raised < high {
        raised
    } else {
        high
    }
}

/// `ScalarFunction` with a finite-difference gradient: evaluates on demand, remembers the
/// last point and counts the evaluations.
struct ScalarFunction<'a, F> {
    fun: F,
    lower: &'a [f64],
    upper: &'a [f64],
    eps: f64,
    x: Vec<f64>,
    f: f64,
    g: Vec<f64>,
    f_updated: bool,
    g_updated: bool,
    nfev: usize,
}

impl<'a, F: FnMut(&[f64]) -> f64> ScalarFunction<'a, F> {
    /// Evaluates the function and its gradient at `x0`.
    fn new(
        fun: F,
        x0: &[f64],
        lower: &'a [f64],
        upper: &'a [f64],
        eps: f64,
    ) -> Result<Self, ValueError> {
        let mut function = Self {
            fun,
            lower,
            upper,
            eps,
            x: x0.to_vec(),
            f: 0.0,
            g: Vec::new(),
            f_updated: false,
            g_updated: false,
            nfev: 0,
        };
        function.update_fun();
        function.update_grad()?;
        Ok(function)
    }

    fn update_fun(&mut self) {
        if !self.f_updated {
            self.f = (self.fun)(&self.x);
            self.nfev += 1;
            self.f_updated = true;
        }
    }

    fn update_grad(&mut self) -> Result<(), ValueError> {
        if !self.g_updated {
            self.update_fun();
            self.g = approx_derivative(
                &mut self.fun,
                &self.x,
                self.f,
                self.eps,
                self.lower,
                self.upper,
            )?;
            self.nfev += self.x.len();
            self.g_updated = true;
        }
        Ok(())
    }

    /// Returns the value and the gradient at `x`, from the cache if `x` is the last point.
    /// A point with a NaN never equals the last one (`np.array_equal`).
    fn fun_and_grad(&mut self, x: &[f64]) -> Result<(f64, &[f64]), ValueError> {
        #[allow(clippy::float_cmp)]
        if x != self.x.as_slice() {
            self.x.copy_from_slice(x);
            self.f_updated = false;
            self.g_updated = false;
        }
        self.update_fun();
        self.update_grad()?;
        Ok((self.f, &self.g))
    }
}

/// Minimizes `fun` from `x0` within bounds like
/// `scipy.optimize.minimize(fun, x0, method="L-BFGS-B", bounds=..., callback=..., options=...)`.
///
/// The bounds are the pairs `(lower[i], upper[i])` of scipy's `bounds`, with the rules of
/// `minimize` and `_minimize_lbfgsb`:
///
/// - Empty slices are `bounds=None`; one pair holds for every variable.
/// - A lower bound of -inf and an upper bound of inf are no bound (scipy's `None`), and so
///   is NaN on either side. A lower bound of inf or an upper bound of -inf is a value:
///   with a NaN on the other side, scipy has no kind of bounds for it and raises a
///   [`KeyError`].
/// - A variable whose bounds are equal (`==`, so also `-0.0` and `0.0`, or two equal
///   infinities) is fixed at its lower bound: `fun` gets the fixed values at their places,
///   the others are minimized. The result has the fixed values in `x` and NaN in `jac`.
///   If all variables are fixed, or there are bounds and no variables, `fun` is evaluated
///   once at the lower bounds and the result has no `jac`, `nit` and `status`; none of the
///   checks of `_minimize_lbfgsb` (4 and 5 below) runs then.
/// - `x0` is clipped into the bounds like numpy clips an array with arrays of bounds.
///
/// `callback` is called after each iteration with the iterate (fixed variables included)
/// and its function value.
///
/// # Errors
///
/// In the order scipy checks:
///
/// 1. [`ValueError::UpperBelowLower`] for a lower bound above its upper bound,
/// 2. [`ValueError::BoundsCount`] for neither one pair nor one per variable,
/// 3. [`ValueError::BoundsViolated`] from the first gradient (it does not occur after the
///    clip), after the first evaluations of `fun`,
/// 4. [`KeyError::BoundKind`] for a lower bound of inf or an upper bound of -inf left by
///    a NaN on the other side,
/// 5. [`ValueError::MaxlsNotPositive`] for `options.maxls < 1`,
///
/// then [`crate::error::NotPorted::Maxcor`] for `options.maxcor` above 10, where scipy
/// minimizes, and [`ValueError::BoundsViolated`] if the solver leaves the bounds during
/// the run. Checks 3 to 5 come after the first evaluations: `fun` is called once and once
/// more per free variable before them.
///
/// # Panics
///
/// If `lower` and `upper` differ in length (scipy's pairs cannot).
pub fn minimize_lbfgsb<F, C>(
    mut fun: F,
    x0: &[f64],
    lower: &[f64],
    upper: &[f64],
    options: &Options,
    mut callback: C,
) -> Result<OptimizeResult, Error>
where
    F: FnMut(&[f64]) -> f64,
    C: FnMut(&[f64], f64),
{
    let n = x0.len();
    assert!(
        lower.len() == upper.len(),
        "{} lower and {} upper bounds are no pairs",
        lower.len(),
        upper.len()
    );
    // `minimize`: `_validate_bounds` compares the bounds as they are (NaN never fails),
    // then broadcasts them to the shape of `x0`.
    if lower.iter().zip(upper).any(|(low, high)| high < low) {
        return Err(ValueError::UpperBelowLower.into());
    }
    let pairs = lower.len();
    if pairs == 0 {
        let free = (vec![f64::NEG_INFINITY; n], vec![f64::INFINITY; n]);
        return minimize_free(fun, x0, &free.0, &free.1, false, options, callback);
    }
    let (lower, upper): (Vec<f64>, Vec<f64>) = if pairs == n {
        (lower.to_vec(), upper.to_vec())
    } else if pairs == 1 {
        (vec![lower[0]; n], vec![upper[0]; n])
    } else {
        return Err(ValueError::BoundsCount.into());
    };

    // `minimize`: variables with equal bounds are fixed (`bounds.lb == bounds.ub`).
    #[allow(clippy::float_cmp)]
    let fixed: Vec<bool> = lower
        .iter()
        .zip(&upper)
        .map(|(low, high)| low == high)
        .collect();
    if fixed.iter().all(|&is_fixed| is_fixed) {
        // `_optimize_result_for_equal_bounds`: one evaluation at the lower bounds.
        let value = fun(&lower);
        return Ok(OptimizeResult {
            x: lower,
            fun: value,
            jac: None,
            nfev: 1,
            nit: None,
            status: None,
            message: "All independent variables were fixed by bounds.".to_owned(),
            success: true,
        });
    }
    if !fixed.contains(&true) {
        return minimize_free(fun, x0, &lower, &upper, true, options, callback);
    }

    // `_Remove_From_Func`: the free variables are minimized, the function and the callback
    // get the fixed values (the lower bounds) at their places.
    let free = |values: &[f64]| -> Vec<f64> {
        values
            .iter()
            .zip(&fixed)
            .filter(|&(_, &is_fixed)| !is_fixed)
            .map(|(&value, _)| value)
            .collect()
    };
    // `_add_to_array`: the free values at their places, `filler` at the fixed ones.
    let insert = |into: &mut [f64], values: &[f64]| {
        let places = (0..n).filter(|&i| !fixed[i]);
        for (i, &value) in places.zip(values) {
            into[i] = value;
        }
    };
    let mut point = lower.clone();
    let mut iterate = lower.clone();
    let reduced = minimize_free(
        |x: &[f64]| {
            insert(&mut point, x);
            fun(&point)
        },
        &free(x0),
        &free(&lower),
        &free(&upper),
        true,
        options,
        |x: &[f64], value: f64| {
            insert(&mut iterate, x);
            callback(&iterate, value);
        },
    )?;
    let mut x = lower.clone();
    insert(&mut x, &reduced.x);
    let jac = reduced.jac.map(|gradient| {
        let mut jac = vec![f64::NAN; n];
        insert(&mut jac, &gradient);
        jac
    });
    Ok(OptimizeResult { x, jac, ..reduced })
}

/// `_minimize_lbfgsb` for variables none of which is fixed. `lower` and `upper` have one
/// bound per variable; `bounded` is whether `minimize` got bounds.
fn minimize_free<F, C>(
    fun: F,
    x0: &[f64],
    lower: &[f64],
    upper: &[f64],
    bounded: bool,
    options: &Options,
    mut callback: C,
) -> Result<OptimizeResult, Error>
where
    F: FnMut(&[f64]) -> f64,
    C: FnMut(&[f64], f64),
{
    let n = x0.len();
    // `new_bounds_to_old` keeps a lower bound above -inf and an upper bound below inf, the
    // others (NaN among them) become None, which `old_bound_to_new` makes infinite again.
    // `_minimize_lbfgsb` would refuse a lower bound above its upper bound now, which the
    // check of `minimize` already excludes.
    let lower: Vec<f64> = lower
        .iter()
        .map(|&low| {
            if low > f64::NEG_INFINITY {
                low
            } else {
                f64::NEG_INFINITY
            }
        })
        .collect();
    let upper: Vec<f64> = upper
        .iter()
        .map(|&high| {
            if high < f64::INFINITY {
                high
            } else {
                f64::INFINITY
            }
        })
        .collect();
    let mut x: Vec<f64> = if bounded {
        (0..n)
            .map(|i| clip_to_array_bounds(x0[i], lower[i], upper[i]))
            .collect()
    } else {
        x0.to_vec()
    };
    let mut function = ScalarFunction::new(fun, &x, &lower, &upper, options.eps)?;
    // `bounds_map` knows no pair with a lower bound of inf or an upper bound of -inf. The
    // other bound is the same infinity: a finite one or the other infinity would be
    // crossed, the same infinity fixed, so only a NaN that became no bound is left.
    for i in 0..n {
        if lower[i] == f64::INFINITY {
            return Err(KeyError::BoundKind(Infinity::Positive).into());
        }
        if upper[i] == f64::NEG_INFINITY {
            return Err(KeyError::BoundKind(Infinity::Negative).into());
        }
    }
    if options.maxls <= 0 {
        return Err(ValueError::MaxlsNotPositive.into());
    }

    let factr = options.ftol / f64::EPSILON;
    let mut solver = Lbfgsb::new(
        &lower,
        &upper,
        options.maxcor,
        factr,
        options.gtol,
        options.maxls,
    )?;
    let mut f = 0.0;
    let mut g = vec![0.0; n];
    let mut n_iterations = 0;
    loop {
        solver.setulb(&mut x, f, &mut g);
        match solver.task() {
            Task::Fg => {
                let (value, gradient) = function.fun_and_grad(&x)?;
                f = value;
                g.copy_from_slice(gradient);
            }
            Task::NewX => {
                n_iterations += 1;
                callback(&x, f);
                if n_iterations >= options.maxiter {
                    solver.stop(Message::StopIterC);
                } else if function.nfev > options.maxfun {
                    solver.stop(Message::StopIter);
                }
            }
            _ => break,
        }
    }
    let status = if solver.task() == Task::Convergence {
        0
    } else if function.nfev > options.maxfun || n_iterations >= options.maxiter {
        1
    } else {
        2
    };
    Ok(OptimizeResult {
        x,
        fun: f,
        jac: Some(g),
        nfev: function.nfev,
        nit: Some(n_iterations),
        status: Some(status),
        message: format!("{}: {}", solver.task().name(), solver.message().text()),
        success: status == 0,
    })
}

#[cfg(test)]
mod tests {
    use super::{Options, minimize_lbfgsb};
    use crate::error::{Error, NotPorted, ValueError};

    fn square(x: &[f64]) -> f64 {
        x.iter().fold(0.0, |total, value| total + value * value)
    }

    /// More than 10 corrections are not ported: an error, not a panic. scipy converges for
    /// `x * x` from 0 with `maxcor=11` in two evaluations. Where scipy raises or does not
    /// minimize, the port does the same.
    #[test]
    fn more_than_ten_corrections_are_refused() {
        let options = Options {
            maxcor: 11,
            ..Options::default()
        };
        let refused = minimize_lbfgsb(square, &[0.0], &[], &[], &options, |_, _| {});
        assert_eq!(
            refused,
            Err(Error::NotPorted(NotPorted::Maxcor { maxcor: 11 }))
        );
        assert_eq!(
            refused.expect_err("refused").to_string(),
            "L-BFGS-B with maxcor=11 is not ported: the port keeps at most 10 corrections, \
             scipy minimizes with any positive number"
        );
        let crossed = minimize_lbfgsb(square, &[0.0], &[1.0], &[0.0], &options, |_, _| {});
        assert_eq!(crossed, Err(Error::Value(ValueError::UpperBelowLower)));
        let fixed = minimize_lbfgsb(square, &[0.0], &[1.0], &[1.0], &options, |_, _| {});
        assert_eq!(fixed.map(|result| result.x), Ok(vec![1.0]));
        let options = Options {
            maxls: 0,
            ..options
        };
        let maxls = minimize_lbfgsb(square, &[0.0], &[], &[], &options, |_, _| {});
        assert_eq!(maxls, Err(Error::Value(ValueError::MaxlsNotPositive)));
    }
}
