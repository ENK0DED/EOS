//! The rolling mean of pandas.
//!
//! Port of `pandas/_libs/window/aggregations.pyx:roll_mean` of pandas 3.1.2 with the
//! windows of `pandas/core/indexers/objects.py:FixedWindowIndexer`, as
//! `Series.rolling(window, center=...).mean()` runs them. Golden cases:
//! `holtwinters/pandas/rolling_mean`, and `holtwinters/initialization/initialization_heuristic`
//! (statsmodels calls it on the history).
//!
//! pandas does not add each window anew: it keeps one sum, adds the values that enter
//! and subtracts those that leave, both with Kahan compensation, and it repairs the
//! result where all values of a window are equal or of one sign. So a mean differs in the
//! last bits from the sum of its window divided by its size.

/// The running state of `roll_mean`.
struct State {
    nobs: usize,
    sum_x: f64,
    neg_ct: usize,
    compensation_add: f64,
    compensation_remove: f64,
    num_consecutive_same_value: usize,
    prev_value: f64,
}

impl State {
    /// Adds a value with Kahan summation: `add_mean`. A NaN is skipped.
    fn add(&mut self, val: f64) {
        if val.is_nan() {
            return;
        }
        self.nobs += 1;
        let y = val - self.compensation_add;
        let t = self.sum_x + y;
        self.compensation_add = t - self.sum_x - y;
        self.sum_x = t;
        if val.is_sign_negative() {
            self.neg_ct += 1;
        }
        // The number of equal values in a row, to remove floating point artifacts.
        #[allow(clippy::float_cmp)]
        if val == self.prev_value {
            self.num_consecutive_same_value += 1;
        } else {
            self.num_consecutive_same_value = 1;
        }
        self.prev_value = val;
    }

    /// Removes a value with Kahan summation: `remove_mean`. A NaN is skipped.
    fn remove(&mut self, val: f64) {
        if val.is_nan() {
            return;
        }
        self.nobs -= 1;
        let y = -val - self.compensation_remove;
        let t = self.sum_x + y;
        self.compensation_remove = t - self.sum_x - y;
        self.sum_x = t;
        if val.is_sign_negative() {
            self.neg_ct -= 1;
        }
    }

    /// Returns the mean of the window, NaN below `minp` values: `calc_mean`.
    fn mean(&self, minp: usize) -> f64 {
        if self.nobs >= minp && self.nobs > 0 {
            #[allow(clippy::cast_precision_loss)]
            let result = self.sum_x / self.nobs as f64;
            if self.num_consecutive_same_value >= self.nobs {
                self.prev_value
            } else if (self.neg_ct == 0 && result < 0.0)
                || (self.neg_ct == self.nobs && result > 0.0)
            {
                // All values have one sign and the mean has the other.
                0.0
            } else {
                result
            }
        } else {
            f64::NAN
        }
    }
}

/// Returns `pd.Series(values).rolling(window, center=center).mean()` as an array.
///
/// The mean of the last `window` values at each position, or with `center` of the window
/// around it (for an even window one more value before than after). Positions whose
/// window is cut off by an end of the series, or holds a NaN or an infinite value, are NaN.
///
/// # Panics
///
/// If `window` is 0.
#[must_use]
pub fn rolling_mean(values: &[f64], window: usize, center: bool) -> Vec<f64> {
    assert!(window > 0, "a window of 0 values is not ported");
    // `_prep_values`: infinite values count as missing.
    let values: Vec<f64> = values
        .iter()
        .map(|&value| if value.is_infinite() { f64::NAN } else { value })
        .collect();
    let count = values.len();
    // `FixedWindowIndexer.get_window_bounds`: start and end of each window, cut to the series.
    let offset = if center { (window - 1) / 2 } else { 0 };
    let end = |i: usize| (i + 1 + offset).min(count);
    let start = |i: usize| (i + 1 + offset).saturating_sub(window).min(count);

    let mut output = Vec::with_capacity(count);
    let mut state = State {
        nobs: 0,
        sum_x: 0.0,
        neg_ct: 0,
        compensation_add: 0.0,
        compensation_remove: 0.0,
        num_consecutive_same_value: 0,
        prev_value: 0.0,
    };
    for i in 0..count {
        let (s, e) = (start(i), end(i));
        if i == 0 || s >= end(i - 1) {
            // A window that does not overlap the one before: start over.
            state = State {
                nobs: 0,
                sum_x: 0.0,
                neg_ct: 0,
                compensation_add: 0.0,
                compensation_remove: 0.0,
                num_consecutive_same_value: 0,
                prev_value: values[s],
            };
            for &val in &values[s..e] {
                state.add(val);
            }
        } else {
            for &val in &values[start(i - 1)..s] {
                state.remove(val);
            }
            for &val in &values[end(i - 1)..e] {
                state.add(val);
            }
        }
        output.push(state.mean(window));
    }
    output
}
