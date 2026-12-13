//! The Python operations on lists of floats that `devices/heatpump.py` uses: `sorted` of
//! floats and of pairs, `bisect_left`, `max` and `min` of a list, and `sorted(set(...))`.
//!
//! Every NaN is a float object of its own here. Python compares a tuple item, a dict key and
//! a set item first by identity, so the same NaN object twice is equal to itself; the
//! recorded inputs hold no NaN object twice, and the port does not model identity.

use eos_coremodel::error::PyError;
use eos_coremodel::pysort;
use eos_numeric::py;

use crate::error::{Error, Result};

/// `IndexError("list index out of range")`.
pub(crate) fn index_error() -> Error {
    Error::Py(PyError::index("list index out of range"))
}

/// `sorted(values)` of floats: CPython's stable list sort with `<`.
pub(crate) fn sorted(values: &[f64]) -> Vec<f64> {
    let mut sorted = values.to_vec();
    // A comparison of floats never raises.
    let _ = pysort::sort(&mut sorted, |a, b| Ok(a < b));
    sorted
}

/// `a < b` of two tuples of floats: the first items that are not equal (`==`) decide by
/// `<`; equal tuples are not less.
fn pair_less(a: (f64, f64), b: (f64, f64)) -> bool {
    #[allow(clippy::float_cmp)]
    if a.0 != b.0 {
        a.0 < b.0
    } else if a.1 != b.1 {
        a.1 < b.1
    } else {
        false
    }
}

/// `sorted(pairs)` of tuples of two floats.
pub(crate) fn sorted_pairs(pairs: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let mut sorted = pairs.to_vec();
    let _ = pysort::sort(&mut sorted, |a, b| Ok(pair_less(*a, *b)));
    sorted
}

/// `bisect_left(values, x)`: the first index whose item is not less than `x`, found by
/// halving as `bisect` does (with NaN the list is not ordered, and the halving decides).
pub(crate) fn bisect_left(values: &[f64], x: f64) -> usize {
    let (mut low, mut high) = (0, values.len());
    while low < high {
        let middle = usize::midpoint(low, high);
        if values[middle] < x {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    low
}

/// `max(values)` of a list of floats: the first item, replaced by each later item that is
/// greater (`>`). A NaN first item stays; a NaN later item never replaces.
///
/// # Errors
///
/// `ValueError("max() iterable argument is empty")` for no items.
pub(crate) fn max_of(values: impl IntoIterator<Item = f64>) -> Result<f64> {
    let mut values = values.into_iter();
    let Some(mut largest) = values.next() else {
        return Err(Error::Py(PyError::value(
            "max() iterable argument is empty",
        )));
    };
    for value in values {
        largest = py::max(largest, value);
    }
    Ok(largest)
}

/// `min(values)` of a list of floats, as [`max_of`] with `<`.
///
/// # Errors
///
/// `ValueError("min() iterable argument is empty")` for no items.
pub(crate) fn min_of(values: impl IntoIterator<Item = f64>) -> Result<f64> {
    let mut values = values.into_iter();
    let Some(mut smallest) = values.next() else {
        return Err(Error::Py(PyError::value(
            "min() iterable argument is empty",
        )));
    };
    for value in values {
        smallest = py::min(smallest, value);
    }
    Ok(smallest)
}

/// The most items a set of a NaN and numbers may have: every order of them is tried.
const MAX_ORDERED_ITEMS: usize = 7;

/// Every result `sorted(set(values))` of floats can have, the first found first.
///
/// Equal values are one item, the first of them kept (of 0.0 and -0.0 the first). Each NaN
/// is an item of its own. Without NaN, or with only NaNs, there is one result. Python hashes
/// a NaN by its address, so the order in which `sorted` sees a NaN among numbers (and so
/// where the NaN ends up and how the numbers around it are ordered) depends on object
/// addresses: then the result of `sorted` is given for every order of the items, each
/// different result once.
///
/// # Errors
///
/// [`Error::Unported`] for a NaN among numbers in a set of more than seven items.
pub(crate) fn sorted_set(values: &[f64]) -> Result<Vec<Vec<f64>>> {
    let mut unique: Vec<f64> = Vec::with_capacity(values.len());
    for &value in values {
        if !unique.contains(&value) {
            unique.push(value);
        }
    }
    let nan = unique.iter().any(|v| v.is_nan());
    if !nan || unique.iter().all(|v| v.is_nan()) {
        return Ok(vec![sorted(&unique)]);
    }
    if unique.len() > MAX_ORDERED_ITEMS {
        return Err(Error::Unported(format!(
            "sorted(set(...)) of a NaN and numbers depends on object addresses, and the \
             port tries every order only up to {MAX_ORDERED_ITEMS} items"
        )));
    }
    let key = |levels: &[f64]| -> Vec<u64> {
        levels
            .iter()
            .map(|v| if v.is_nan() { u64::MAX } else { v.to_bits() })
            .collect()
    };
    let mut results: Vec<Vec<f64>> = Vec::new();
    let mut keys: Vec<Vec<u64>> = Vec::new();
    let mut order = unique;
    permute(&mut order, 0, &mut |order| {
        let levels = sorted(order);
        let levels_key = key(&levels);
        if !keys.contains(&levels_key) {
            keys.push(levels_key);
            results.push(levels);
        }
    });
    Ok(results)
}

/// Calls `visit` with every order of `items[start..]` (after `items[..start]`).
fn permute(items: &mut [f64], start: usize, visit: &mut impl FnMut(&[f64])) {
    if start + 1 >= items.len() {
        visit(items);
        return;
    }
    for index in start..items.len() {
        items.swap(start, index);
        permute(items, start + 1, visit);
        items.swap(start, index);
    }
}
