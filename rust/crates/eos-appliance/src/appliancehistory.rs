//! Which orders of a day an appliance may still run, given what is reported: port of
//! `akkudoktoreos/devices/appliancehistory.py`.
//!
//! A run serves one order: one configured cycle of one local day. The reports only say how
//! many runs there were and when some of them started. A history is one possible set of
//! past runs. An order may be planned only if, in every possible history, all past runs can
//! be matched to the other orders.
//!
//! A set of orders (a mask, a choice) is a bit set, here a `u64`; the masks come from
//! [`crate::appliancemasks`], which holds at most 63 cycles.

use std::collections::BTreeSet;

use eos_numeric::MEMORY_BOUND;
use eos_numeric::py;
use eos_time::error::{Kind, PyError};
use eos_time::pyint::{BigInt, cmp_i64_f64};
use eos_time::pystr;

/// `MAX_EXACT_CYCLES`: above this many cycles of an appliance per day the strict rule
/// applies.
pub const MAX_EXACT_CYCLES: i64 = 8;
/// `MAX_ORDER_SETS`: above this many sets of orders per appliance the strict rule applies.
pub const MAX_ORDER_SETS: i64 = 256;
/// `MAX_EXACT_APPLIANCES`: above this many appliances the strict rule applies.
pub const MAX_EXACT_APPLIANCES: i64 = 10;

/// `OpenOrders`: the orders of the planning day that may still be run. Every check uses
/// this rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OpenOrders {
    /// `num_orders`: number of orders of the day.
    pub num_orders: i64,
    /// `left`: how many runs are left for the day.
    pub left: i64,
    /// `touched`: orders a past run may have served; only for the strict rule.
    pub touched: u64,
    /// `safe`: the result of [`safe_choices`], `None` for the strict rule.
    pub safe: Option<Vec<bool>>,
}

impl OpenOrders {
    /// `OpenOrders(num_orders, left)` with the defaults `touched=0` and `safe=None`.
    #[must_use]
    pub fn new(num_orders: i64, left: i64) -> Self {
        Self {
            num_orders,
            left,
            touched: 0,
            safe: None,
        }
    }

    /// `allows(choice)`: whether all orders of the choice (bit set) may be run.
    ///
    /// # Errors
    ///
    /// `IndexError` for a choice beyond `safe`.
    pub fn allows(&self, choice: u64) -> Result<bool, PyError> {
        if i64::from(choice.count_ones()) > self.left {
            return Ok(false);
        }
        match &self.safe {
            None => Ok(choice & self.touched == 0),
            Some(safe) => usize::try_from(choice)
                .ok()
                .and_then(|index| safe.get(index).copied())
                .ok_or_else(|| PyError::new(Kind::IndexError, "list index out of range")),
        }
    }

    /// `most()`: how many orders may be run at most.
    #[must_use]
    pub fn most(&self) -> i64 {
        match &self.safe {
            None => 0.max(
                self.left
                    .min(self.num_orders - i64::from(self.touched.count_ones())),
            ),
            Some(safe) => (0..safe.len() as u64)
                .filter(|&choice| self.allows(choice).unwrap_or(false))
                .map(|choice| i64::from(choice.count_ones()))
                .max()
                .unwrap_or(0),
        }
    }
}

/// `1 << n` of a negative `n`.
fn negative_shift() -> PyError {
    PyError::value("negative shift count")
}

/// `exact_rule_applies(num_orders)`: whether the exact rule is evaluated for an appliance
/// with this many orders.
///
/// # Errors
///
/// `ValueError("negative shift count")` for a negative number of orders.
pub fn exact_rule_applies(num_orders: i64) -> Result<bool, PyError> {
    if num_orders > MAX_EXACT_CYCLES {
        return Ok(false);
    }
    if num_orders < 0 {
        return Err(negative_shift());
    }
    Ok(1 << num_orders <= MAX_ORDER_SETS)
}

/// `safe_choices(num_orders, known, unknown, possible)`: for each choice of orders (bit
/// set) whether it is open in every history.
///
/// A choice Q is open in every history exactly if, for every set S of orders that contains
/// Q, at most `len(S) - len(Q)` past runs can serve different orders of S at once. Only
/// readings that lie entirely in S count.
///
/// `known` has for each run with a reported start the masks it may have; `unknown` is the
/// number of further runs, whose start is not known, and `possible` the masks such a run
/// may have.
///
/// # Errors
///
/// `ValueError("negative shift count")` for a negative number of orders, `OverflowError`
/// for 63 or more (`[0] * (1 << num_orders)`), and `MemoryError` for a list above
/// [`MEMORY_BOUND`] bytes, which the reference gets or not depending on the memory of its
/// machine.
pub fn safe_choices(
    num_orders: i64,
    known: &[BTreeSet<u64>],
    unknown: i64,
    possible: &BTreeSet<u64>,
) -> Result<Vec<bool>, PyError> {
    if num_orders < 0 {
        return Err(negative_shift());
    }
    if num_orders >= 63 {
        return Err(PyError::overflow(
            "cannot fit 'int' into an index-sized integer",
        ));
    }
    let size: u64 = 1 << num_orders;
    // A list of `size` references.
    let bytes = size.saturating_mul(8);
    if bytes > MEMORY_BOUND {
        return Err(PyError::new(
            Kind::MemoryError,
            format!(
                "a list of {size} items takes {bytes} bytes: whether the reference gets them \
                 depends on the memory of its machine, and the port creates no list above \
                 {MEMORY_BOUND} bytes"
            ),
        ));
    }
    let unknown = unknown.min(num_orders);
    #[allow(clippy::cast_possible_truncation)]
    let mut spare = vec![0_i64; size as usize];
    for orders in 0..size {
        let mut options: Vec<u64> = known
            .iter()
            .map(|masks| union_within(masks, orders))
            .collect();
        let further = union_within(possible, orders);
        for _ in 0..unknown.max(0) {
            options.push(further);
        }
        #[allow(clippy::cast_possible_truncation)]
        let index = orders as usize;
        spare[index] = i64::from(orders.count_ones()) - matching(&options, num_orders)?;
    }
    for order in 0..num_orders {
        for orders in 0..size {
            if (orders >> order) & 1 == 0 {
                #[allow(clippy::cast_possible_truncation)]
                let (index, wider) = (orders as usize, (orders | 1 << order) as usize);
                spare[index] = spare[index].min(spare[wider]);
            }
        }
    }
    Ok(spare
        .iter()
        .enumerate()
        .map(|(choice, &free)| i64::from(choice.count_ones()) <= free)
        .collect())
}

/// `touched_orders(known, unknown, possible)`: all orders that a past run may have
/// served; the strict rule leaves them out.
#[must_use]
pub fn touched_orders(known: &[BTreeSet<u64>], unknown: i64, possible: &BTreeSet<u64>) -> u64 {
    let further = if unknown == 0 { None } else { Some(possible) };
    known
        .iter()
        .chain(further)
        .flatten()
        .fold(0, |touched, mask| touched | mask)
}

/// `_union_within(masks, orders)`: the union of the masks that lie entirely in `orders`.
fn union_within(masks: &BTreeSet<u64>, orders: u64) -> u64 {
    masks
        .iter()
        .filter(|&&mask| mask & !orders == 0)
        .fold(0, |union, mask| union | mask)
}

/// `_matching(options, num_orders)`: how many runs can serve different orders at once
/// (augmenting paths, each order taken at the lowest free bit first).
///
/// The depth of `place` is at most the number of orders: each call marks a new order as
/// seen before it goes deeper.
fn matching(options: &[u64], num_orders: i64) -> Result<i64, PyError> {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let mut taken: Vec<Option<usize>> = vec![None; num_orders.max(0) as usize];

    fn place(
        options: &[u64],
        taken: &mut [Option<usize>],
        run: usize,
        mut seen: u64,
    ) -> Result<(bool, u64), PyError> {
        let mut free = options[run] & !seen;
        while free != 0 {
            let order = free.trailing_zeros() as usize;
            seen |= 1 << order;
            let holder = *taken
                .get(order)
                .ok_or_else(|| PyError::new(Kind::IndexError, "list index out of range"))?;
            let placed = match holder {
                None => true,
                Some(other) => {
                    let (placed, after) = place(options, taken, other, seen)?;
                    seen = after;
                    placed
                }
            };
            if placed {
                taken[order] = Some(run);
                return Ok((true, seen));
            }
            free = options[run] & !seen;
        }
        Ok((false, seen))
    }

    let mut count = 0;
    for run in 0..options.len() {
        if options[run] != 0 && place(options, &mut taken, run, 0)?.0 {
            count += 1;
        }
    }
    Ok(count)
}

/// `run_ends(reports, finished, duration)`: when reported runs ended, if their reports or
/// the next start tell it.
///
/// `reports` are the items of the dict of the time stamp of each start and of its last
/// report, in its order (keys that are equal, as `0.0` and `-0.0`, are one key of the
/// dict: the first key with the last value); `finished` are the time stamps of the reports
/// as finished; `duration` is the duration of a run [s]. The result is the items of the
/// dict of the ends, by start.
///
/// # Errors
///
/// `NotImplementedError` for a NaN start: each NaN is a key of its own in a dict, and
/// `sorted` orders NaNs by their place; time stamps are never NaN.
pub fn run_ends(
    reports: &[(f64, f64)],
    finished: &[f64],
    duration: f64,
) -> Result<Vec<(f64, f64)>, PyError> {
    let mut items: Vec<(f64, f64)> = Vec::with_capacity(reports.len());
    for &(start, report) in reports {
        if start.is_nan() {
            return Err(PyError::new(
                Kind::NotImplementedError,
                "run_ends of a NaN start is not ported",
            ));
        }
        match items.iter_mut().find(|(key, _)| *key == start) {
            Some(item) => item.1 = report,
            None => items.push((start, report)),
        }
    }
    let mut stops: Vec<Option<f64>> = Vec::with_capacity(items.len());
    for &(start, report) in &items {
        let later = finished
            .iter()
            .copied()
            .filter(|&moment| moment > report && moment >= start);
        stops.push(later.reduce(py::min));
    }
    let stop_of = |index: usize, default: f64| stops[index].unwrap_or(default);
    let overlap = |before: usize, start: usize| {
        let stop = stop_of(before, f64::INFINITY);
        // A stop reported before the start became known belongs to the run before it.
        stop > items[start].0
            && (items[before].0 + duration > items[start].0 || items[start].1 >= stop)
    };
    let mut order: Vec<usize> = (0..items.len()).collect();
    // No NaN and no two equal keys: the order is total.
    order.sort_by(|&a, &b| items[a].0.total_cmp(&items[b].0));
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for start in order {
        match groups.last_mut() {
            Some(group) if group.iter().any(|&before| overlap(before, start)) => group.push(start),
            _ => groups.push(vec![start]),
        }
    }
    let mut ends = Vec::with_capacity(items.len());
    for (index, group) in groups.iter().enumerate() {
        let following = groups
            .get(index + 1)
            .map_or(f64::INFINITY, |next| items[next[0]].0);
        let end = if let [single] = group.as_slice() {
            stop_of(*single, f64::INFINITY)
        } else {
            // Without a report as finished a run may have lasted until the next one.
            let unknown = if following < f64::INFINITY {
                following
            } else {
                0.0
            };
            group
                .iter()
                .map(|&start| py::max(items[start].0 + duration, stop_of(start, unknown)))
                .reduce(py::max)
                .unwrap_or(f64::NEG_INFINITY)
        };
        let end = py::min(end, following);
        if end < f64::INFINITY {
            ends.extend(group.iter().map(|&start| (items[start].0, end)));
        }
    }
    Ok(ends)
}

/// A reported count of completed cycles, by its Python type.
#[derive(Clone, Debug, PartialEq)]
pub enum CountValue {
    /// `None`.
    None,
    /// A `bool`: never a count.
    Bool(bool),
    /// An `int`.
    Int(BigInt),
    /// A `float`.
    Float(f64),
    /// A `str`, read with `float(value)`.
    Str(String),
    /// Any other value, for which `float(value)` raises a `TypeError`.
    Other,
}

/// `count_of_day(values, num_cycles)`: the completed cycles of the day and why a reported
/// value was not used.
///
/// A missing count is 0. A count above the configured cycles means that all are done. Any
/// other invalid count is replaced by the last valid one of the same day, `None` if there
/// is none: the appliance must not be planned then.
///
/// # Errors
///
/// `OverflowError("int too large to convert to float")` for an int beyond the floats, which
/// the `except (TypeError, ValueError)` of the reference does not catch.
pub fn count_of_day(
    values: &[CountValue],
    num_cycles: i64,
) -> Result<(Option<i64>, Option<&'static str>), PyError> {
    let mut reason = None;
    for value in values.iter().rev() {
        let count = match value {
            CountValue::Bool(_) | CountValue::None | CountValue::Other => f64::NAN,
            CountValue::Int(int) => int.to_f64()?,
            CountValue::Float(float) => *float,
            CountValue::Str(text) => pystr::float(text).unwrap_or(f64::NAN),
        };
        // `int(count) == count`: a finite float is an int exactly if it has no fraction.
        if count.is_finite() && count >= 0.0 && count.fract() == 0.0 {
            if cmp_i64_f64(num_cycles, count) == Some(std::cmp::Ordering::Less) {
                return Ok((
                    Some(num_cycles),
                    Some(reason.unwrap_or("above the configured cycles")),
                ));
            }
            // At most `num_cycles`, so it fits.
            #[allow(clippy::cast_possible_truncation)]
            return Ok((Some(count as i64), reason));
        }
        reason = Some("invalid");
    }
    Ok(if values.is_empty() {
        (Some(0), None)
    } else {
        (None, reason)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nan_start_is_not_ported() {
        let error = run_ends(&[(f64::NAN, 1.0)], &[2.0], 1.0).unwrap_err();
        assert_eq!(error.kind, Kind::NotImplementedError);
    }

    #[test]
    fn choices_above_the_memory_bound_are_refused_before_any_list() {
        // 2**40 choices would take 8 TiB; the check comes before the list.
        let error = safe_choices(40, &[], 0, &BTreeSet::from([0])).unwrap_err();
        assert_eq!(error.kind, Kind::MemoryError);
        // 2**32 items of 8 bytes are exactly the bound: allowed by the check, so only the
        // size is checked here, without the list.
        assert_eq!((1_u64 << 32) * 8, MEMORY_BOUND);
    }
}
