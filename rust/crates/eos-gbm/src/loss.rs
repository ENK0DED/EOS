//! The loss of the regressor: half squared error with identity link.
//!
//! Port of `sklearn/_loss/loss.py:HalfSquaredError` and of its compiled part
//! `sklearn/_loss/_loss.pyx.tp:CyHalfSquaredError`, without sample weights (the reference
//! passes none), so that the hessian is the constant 1.

use eos_numeric::np;

/// Returns the raw prediction of a model without trees: the mean of the targets.
///
/// Port of `loss.py:BaseLoss.fit_intercept_only`: `np.average(y_true)` is numpy's mean
/// with its pairwise sum, and the identity link changes nothing.
#[must_use]
pub fn fit_intercept_only(y_true: &[f64]) -> f64 {
    np::mean(y_true)
}

/// Writes the gradient of the loss for each sample into `gradient_out`.
///
/// Port of `_loss.pyx.tp:CyHalfSquaredError.gradient` with
/// `cgradient_half_squared_error`: the difference is computed in float64 and stored as
/// float32 (`G_H_DTYPE`), which rounds it to the nearest float32.
///
/// # Panics
///
/// If the slices differ in length.
pub fn gradient(y_true: &[f64], raw_prediction: &[f64], gradient_out: &mut [f32]) {
    assert!(
        y_true.len() == raw_prediction.len() && y_true.len() == gradient_out.len(),
        "targets, predictions and gradients must have the same length"
    );
    for ((out, &target), &raw) in gradient_out.iter_mut().zip(y_true).zip(raw_prediction) {
        #[allow(clippy::cast_possible_truncation)]
        let rounded = (raw - target) as f32;
        *out = rounded;
    }
}
