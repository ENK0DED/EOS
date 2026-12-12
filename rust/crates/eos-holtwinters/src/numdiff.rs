//! Finite-difference gradient as scipy's minimizers compute it.
//!
//! Port of `scipy/optimize/_numdiff.py:approx_derivative` of scipy 1.17.1 for what
//! L-BFGS-B without a gradient asks: `method="2-point"`, an absolute step and bounds, for a
//! function that returns one float. Golden cases: `holtwinters/scipy/gradient`.

use eos_numeric::np;

use crate::error::ValueError;

/// `_eps_for_method` for doubles and two points: the root of the machine precision.
const RELATIVE_STEP: f64 = 1.490_116_119_384_765_6e-8;

/// Returns the steps of `_adjust_scheme_to_bounds(x0, h, 1, "1-sided", lb, ub)`.
///
/// A step that leaves the bounds is turned round if the other direction has room for it;
/// if neither has, the step becomes the distance to the farther bound.
fn adjust_scheme_to_bounds(x0: &[f64], h: &mut [f64], lower: &[f64], upper: &[f64]) {
    let unbounded = lower.iter().all(|&bound| bound == f64::NEG_INFINITY)
        && upper.iter().all(|&bound| bound == f64::INFINITY);
    if unbounded {
        return;
    }
    for i in 0..x0.len() {
        let step = h[i];
        let lower_dist = x0[i] - lower[i];
        let upper_dist = upper[i] - x0[i];
        let x = x0[i] + step;
        let violated = x < lower[i] || x > upper[i];
        let fitting = step.abs() <= np::maximum(lower_dist, upper_dist);
        if violated && fitting {
            h[i] = -step;
        }
        if upper_dist >= lower_dist && !fitting {
            h[i] = upper_dist;
        }
        if upper_dist < lower_dist && !fitting {
            h[i] = -lower_dist;
        }
    }
}

/// Returns `approx_derivative(fun, x0, method="2-point", abs_step=abs_step, f0=f0,
/// bounds=(lower, upper))`: the forward (or backward) differences of `fun` at `x0`.
///
/// `fun` is called once per variable, in order. The step is `abs_step` unless adding it
/// does not change the variable; then it is `sqrt(eps) * max(1, |x0|)` with the sign of
/// the variable. The difference of the function values is divided by the step as it comes
/// out of the addition, `(x0 + h) - x0`.
///
/// # Errors
///
/// [`ValueError::BoundsViolated`] if a variable is outside its bounds.
///
/// # Panics
///
/// If the slices differ in length.
pub fn approx_derivative<F: FnMut(&[f64]) -> f64>(
    fun: &mut F,
    x0: &[f64],
    f0: f64,
    abs_step: f64,
    lower: &[f64],
    upper: &[f64],
) -> Result<Vec<f64>, ValueError> {
    let n = x0.len();
    assert!(
        lower.len() == n && upper.len() == n,
        "bounds need {n} elements"
    );
    if (0..n).any(|i| x0[i] < lower[i] || x0[i] > upper[i]) {
        return Err(ValueError::BoundsViolated);
    }
    let mut h: Vec<f64> = x0
        .iter()
        .map(|&x| {
            // A step that is lost in the variable: fall back to a relative step.
            if (x + abs_step) - x == 0.0 {
                let sign = if x >= 0.0 { 1.0 } else { -1.0 };
                RELATIVE_STEP * sign * np::maximum(1.0, x.abs())
            } else {
                abs_step
            }
        })
        .collect();
    adjust_scheme_to_bounds(x0, &mut h, lower, upper);
    let mut x1 = x0.to_vec();
    let mut gradient = Vec::with_capacity(n);
    for i in 0..n {
        x1[i] = x0[i] + h[i];
        let f1 = fun(&x1);
        x1[i] = x0[i];
        let dx = (x0[i] + h[i]) - x0[i];
        gradient.push((f1 - f0) / dx);
    }
    Ok(gradient)
}
