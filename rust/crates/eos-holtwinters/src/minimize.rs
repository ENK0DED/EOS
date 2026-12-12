//! `scipy.optimize.minimize(method="L-BFGS-B")` without a gradient.
//!
//! Port of the driver `scipy/optimize/_lbfgsb_py.py:_minimize_lbfgsb` of scipy 1.17.1 and
//! of what it uses of `_differentiable_functions.py:ScalarFunction`: the function is
//! differentiated with [`crate::numdiff::approx_derivative`], and its value and gradient
//! are cached for the last point. Golden cases: `holtwinters/scipy/minimize_lbfgsb`.
//!
//! Not ported: variables fixed by equal bounds (scipy takes them out of the problem
//! before it starts), a gradient of the caller, and the options `disp` and `iprint`.

use eos_numeric::np;

use crate::error::ValueError;
use crate::lbfgsb::{Lbfgsb, Message, Task};
use crate::numdiff::approx_derivative;

/// The options of `_minimize_lbfgsb`, with scipy's defaults.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Number of corrections kept for the limited memory matrix.
    pub maxcor: usize,
    /// Stop when `(f_k - f_{k+1}) / max(|f_k|, |f_{k+1}|, 1) <= ftol`.
    pub ftol: f64,
    /// Stop when the largest component of the projected gradient is at most this.
    pub gtol: f64,
    /// Absolute step of the finite-difference gradient.
    pub eps: f64,
    /// Stop after an iteration that brought the function evaluations above this.
    pub maxfun: usize,
    /// Most iterations.
    pub maxiter: usize,
    /// Most steps of a line search.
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
#[derive(Clone, Debug, PartialEq)]
pub struct OptimizeResult {
    /// The solution.
    pub x: Vec<f64>,
    /// The function value of the last evaluation. After a failed line search this is not
    /// the value at `x`: scipy restores `x` and `jac` but not the value.
    pub fun: f64,
    /// The finite-difference gradient that belongs to `x`.
    pub jac: Vec<f64>,
    /// Number of function evaluations, those of the gradients included.
    pub nfev: usize,
    /// Number of iterations.
    pub nit: usize,
    /// 0 for convergence, 1 for the limit of evaluations or iterations, 2 otherwise.
    pub status: i32,
    /// Why the minimizer stopped.
    pub message: String,
    /// Whether `status` is 0.
    pub success: bool,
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
/// An infinite bound is no bound. `callback` is called after each iteration with the
/// iterate and its function value.
///
/// # Errors
///
/// [`ValueError::UpperBelowLower`] for a lower bound above its upper bound, and
/// [`ValueError::BoundsViolated`] if the solver leaves the bounds (it should not).
///
/// # Panics
///
/// If the slices differ in length, if a lower bound equals its upper bound, or if
/// `options.maxcor` is above 10 (both not ported).
pub fn minimize_lbfgsb<F, C>(
    fun: F,
    x0: &[f64],
    lower: &[f64],
    upper: &[f64],
    options: &Options,
    mut callback: C,
) -> Result<OptimizeResult, ValueError>
where
    F: FnMut(&[f64]) -> f64,
    C: FnMut(&[f64], f64),
{
    let n = x0.len();
    assert!(
        lower.len() == n && upper.len() == n,
        "bounds need {n} elements"
    );
    if (0..n).any(|i| lower[i] > upper[i]) {
        return Err(ValueError::UpperBelowLower);
    }
    #[allow(clippy::float_cmp)]
    let fixed = (0..n).any(|i| lower[i] == upper[i]);
    assert!(!fixed, "variables fixed by equal bounds are not ported");

    let factr = options.ftol / f64::EPSILON;
    let mut x: Vec<f64> = (0..n)
        .map(|i| np::clip(x0[i], lower[i], upper[i]))
        .collect();
    let mut function = ScalarFunction::new(fun, &x, lower, upper, options.eps)?;
    let mut solver = Lbfgsb::new(
        lower,
        upper,
        options.maxcor,
        factr,
        options.gtol,
        options.maxls,
    );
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
        jac: g,
        nfev: function.nfev,
        nit: n_iterations,
        status,
        message: format!("{}: {}", solver.task().name(), solver.message().text()),
        success: status == 0,
    })
}
