//! The objective of the Holt-Winters fit: the one-step errors of the smoother.
//!
//! Port of `statsmodels/tsa/holtwinters/_exponential_smoothers.pyx` (`HoltWintersArgs`,
//! `holt_win_init`, `holt_win__add`, `to_restricted`) and of
//! `statsmodels/tsa/holtwinters/_smoothers.py:to_unrestricted` of statsmodels 0.15.0, for
//! the model with an additive seasonal component and no trend. Golden cases:
//! `holtwinters/smoother/holt_win_add`.

use eos_numeric::py;

use crate::openblas::ddot;

/// The distance the smoothing level keeps from 0 and 1: `np.sqrt(np.finfo(float).eps)`.
pub const LOWER_BOUND: f64 = 1.490_116_119_384_765_6e-8;

/// The bounds of the smoothing level, trend and seasonal parameters, `[lower, upper]` each.
pub type Bounds = [[f64; 2]; 3];

/// Returns `to_restricted(p, sel, bounds)`: the smoothing parameters `(alpha, beta, gamma)`
/// from their values in the unrestricted space `[0, 1]`, so that they satisfy the bounds
/// and `beta <= alpha`, `gamma <= 1 - alpha`. A parameter that is not selected stays.
#[must_use]
pub fn to_restricted(p: &[f64], sel: &[bool], bounds: &Bounds) -> (f64, f64, f64) {
    let (mut a, mut b, mut g) = (p[0], p[1], p[2]);
    if sel[0] {
        let lb = py::max(LOWER_BOUND, bounds[0][0]);
        let ub = py::min(1.0 - LOWER_BOUND, bounds[0][1]);
        a = lb + a * (ub - lb);
    }
    if sel[1] {
        let lb = bounds[1][0];
        let ub = py::min(a, bounds[1][1]);
        b = lb + b * (ub - lb);
    }
    if sel[2] {
        let lb = bounds[2][0];
        let ub = py::min(1.0 - a, bounds[2][1]);
        g = lb + g * (ub - lb);
    }
    (a, b, g)
}

/// Returns `to_unrestricted(p, sel, bounds)`: the inverse of [`to_restricted`].
#[must_use]
pub fn to_unrestricted(p: &[f64], sel: &[bool], bounds: &Bounds) -> (f64, f64, f64) {
    let (mut a, mut b, mut g) = (p[0], p[1], p[2]);
    if sel[0] {
        let lb = py::max(LOWER_BOUND, bounds[0][0]);
        let ub = py::min(1.0 - LOWER_BOUND, bounds[0][1]);
        a = (a - lb) / (ub - lb);
    }
    if sel[1] {
        let lb = bounds[1][0];
        let ub = py::min(p[0], bounds[1][1]);
        b = (b - lb) / (ub - lb);
    }
    if sel[2] {
        let lb = bounds[2][0];
        let ub = py::min(1.0 - p[0], bounds[2][1]);
        g = (g - lb) / (ub - lb);
    }
    (a, b, g)
}

/// The arguments of the smoothers, `HoltWintersArgs`.
#[derive(Clone, Debug)]
pub struct HoltWintersArgs<'a> {
    /// Which entries of `p` the minimizer varies.
    pub xi: Vec<bool>,
    /// All parameters: alpha, beta, gamma, initial level, initial trend, phi and the
    /// initial seasonal values. A call writes its `x` into the entries selected by `xi`.
    pub p: Vec<f64>,
    /// The bounds of alpha, beta and gamma.
    pub bounds: Bounds,
    /// The series.
    pub y: &'a [f64],
    /// The seasonal period.
    pub m: usize,
    /// Whether alpha and gamma in `p` are in the unrestricted space.
    pub transform: bool,
    /// Work array: the levels.
    l: Vec<f64>,
    /// Work array: the seasonal values.
    s: Vec<f64>,
}

impl<'a> HoltWintersArgs<'a> {
    /// Collects the arguments like `HoltWintersArgs(xi, p, bounds, y, m, len(y), transform)`.
    ///
    /// # Panics
    ///
    /// If `xi` and `p` do not have `6 + m` entries each, or `y` is empty.
    #[must_use]
    pub fn new(
        xi: Vec<bool>,
        p: Vec<f64>,
        bounds: Bounds,
        y: &'a [f64],
        m: usize,
        transform: bool,
    ) -> Self {
        assert!(
            xi.len() == 6 + m && p.len() == 6 + m,
            "xi and p need 6 + {m} entries"
        );
        assert!(!y.is_empty(), "an empty series");
        let n = y.len();
        Self {
            xi,
            p,
            bounds,
            y,
            m,
            transform,
            l: vec![0.0; n],
            s: vec![0.0; n + m - 1],
        }
    }
}

/// Returns the one-step errors of `holt_win__add(x, hw_args)`: additive seasonal
/// component, no trend.
///
/// `x` holds the parameters selected by `hw_args.xi`, in order; they are written into
/// `hw_args.p` and stay there.
///
/// # Panics
///
/// If `x` has fewer entries than `hw_args.xi` selects.
pub fn holt_win_add(x: &[f64], hw_args: &mut HoltWintersArgs<'_>) -> Vec<f64> {
    // `holt_win_init`
    let mut values = x.iter();
    for (parameter, selected) in hw_args.p.iter_mut().zip(&hw_args.xi) {
        if *selected {
            *parameter = *values
                .next()
                .expect("x has an entry per selected parameter");
        }
    }
    let (alpha, gamma) = if hw_args.transform {
        let (alpha, _, gamma) = to_restricted(&hw_args.p, &hw_args.xi, &hw_args.bounds);
        (alpha, gamma)
    } else {
        (hw_args.p[0], hw_args.p[2])
    };
    let alphac = 1.0 - alpha;
    let gammac = 1.0 - gamma;
    let (y, m, n) = (hw_args.y, hw_args.m, hw_args.y.len());
    let l = &mut hw_args.l;
    let s = &mut hw_args.s;
    l[0] = hw_args.p[3];
    s[..m].copy_from_slice(&hw_args.p[6..6 + m]);

    let mut err = vec![0.0; n];
    err[0] = y[0] - (l[0] + s[0]);
    for i in 1..n {
        l[i] = (alpha * y[i - 1]) - (alpha * s[i - 1]) + (alphac * l[i - 1]);
        s[i + m - 1] = gamma * y[i - 1] - (gamma * l[i - 1]) + (gammac * s[i - 1]);
        err[i] = y[i] - (l[i] + s[i]);
    }
    err
}

/// Returns the sum of squared errors that the minimizer sees: `err.T @ err` of
/// [`holt_win_add`], which numpy computes with the dot product of OpenBLAS.
pub fn sum_of_squared_errors(x: &[f64], hw_args: &mut HoltWintersArgs<'_>) -> f64 {
    let err = holt_win_add(x, hw_args);
    ddot(&err, &err)
}
