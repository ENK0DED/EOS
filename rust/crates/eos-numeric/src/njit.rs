//! Array reductions and loops as numba 0.68 compiles them.
//!
//! Inside a function compiled with `njit`:
//!
//! The scalar operations of compiled code (`min`, `max`, `/`, `//`, `%`, `int()`) are in
//! [`crate::py`]. A stable `np.argsort` in compiled code is [`crate::np::argsort_stable`].
//! [`range`] is the loop over `range(start, stop)`.
//!
//! Every function is replayed against golden cases in `tests/golden_njit.rs`.

/// Returns the positions of `range(start, stop)` of compiled code.
///
/// The loop takes `stop - start` positions from `start` on, and none if that difference is
/// not positive. numba takes the difference in 64 bits, and where it does not fit, it
/// wraps (measured on numba 0.68.1, golden case `numeric/njit_range`). So
/// `range(1, i64::MIN)` takes `i64::MAX` positions from 1 on, which is how a count that
/// `int()` made of a NaN runs a loop, and `range(-1, i64::MAX)` takes none. Python itself
/// takes no position for a stop below the start and all of them for the second. The
/// positions wrap like the difference: `range(i64::MAX, i64::MIN + 1)` takes two,
/// `i64::MAX` and then `i64::MIN`.
pub fn range(start: i64, stop: i64) -> impl Iterator<Item = i64> {
    let count = stop.wrapping_sub(start).max(0);
    // The counter of compiled code wraps: after `i64::MAX` comes `i64::MIN`.
    (0..count).map(move |step| start.wrapping_add(step))
}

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

#[cfg(test)]
mod tests {
    use super::{pow_int, round_digits};

    #[test]
    #[should_panic(expected = "the exponent i64::MIN")]
    fn the_smallest_int_exponent_panics_where_compiled_code_raises() {
        let _ = pow_int(1.5, i64::MIN);
    }

    #[test]
    #[should_panic(expected = "the digit count i64::MIN")]
    fn the_smallest_digit_count_panics_where_compiled_code_raises() {
        let _ = round_digits(1.5, i64::MIN);
    }

    #[test]
    fn the_smallest_digit_count_returns_what_is_not_finite() {
        // round(nan, -2**63) is nan and round(inf, -2**63) is inf in compiled code.
        assert!(round_digits(f64::NAN, i64::MIN).is_nan());
        assert_eq!(round_digits(f64::INFINITY, i64::MIN), f64::INFINITY);
    }
}
