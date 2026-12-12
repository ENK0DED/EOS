//! Array reductions as numba 0.68 compiles them.
//!
//! Inside a function compiled with `njit`, the methods of a numpy array are numba's own
//! loops, not numpy's. Their results differ from numpy's in the last bits (`sum`) and in
//! the sign of a zero (`max`, `min`). Use these functions for code that is compiled in the
//! reference and [`crate::np`] for code that is not.
//!
//! The scalar operations of compiled code (`min`, `max`, `/`, `//`, `%`, `int()`) are in
//! [`crate::py`]. A stable `np.argsort` in compiled code is [`crate::np::argsort_stable`].
//!
//! Every function is replayed against golden cases in `tests/golden_njit.rs`.

/// Returns `values.sum()` or `np.sum(values)` of compiled code: the sum from left to
/// right, starting at `0.0`.
///
/// numpy outside of compiled code adds in pairs of blocks, see [`crate::np::sum`]. The
/// builtin `sum()` over the elements of a numpy array outside of compiled code is this sum
/// too. An iterator's `sum()` is not: Rust starts at `-0.0`, so the sum of `[-0.0]` and of
/// nothing differs.
#[must_use]
pub fn sum(values: &[f64]) -> f64 {
    let mut sum = 0.0;
    for &value in values {
        sum += value;
    }
    sum
}

/// Returns `values.max()` of compiled code: NaN if a value is NaN, else the first of the
/// largest values (of two zeros of different sign the first).
///
/// `None` for no values, where numba raises `ValueError`.
#[must_use]
pub fn max(values: &[f64]) -> Option<f64> {
    extreme(values, |value, best| value > best)
}

/// Returns `values.min()` of compiled code: NaN if a value is NaN, else the first of the
/// smallest values (of two zeros of different sign the first).
///
/// `None` for no values, where numba raises `ValueError`.
#[must_use]
pub fn min(values: &[f64]) -> Option<f64> {
    extreme(values, |value, best| value < best)
}

/// Returns the first value no other value beats, or the first NaN.
fn extreme(values: &[f64], beats: impl Fn(f64, f64) -> bool) -> Option<f64> {
    let (&first, rest) = values.split_first()?;
    let mut best = first;
    if best.is_nan() {
        return Some(best);
    }
    for &value in rest {
        if value.is_nan() {
            return Some(value);
        }
        if beats(value, best) {
            best = value;
        }
    }
    Some(best)
}
