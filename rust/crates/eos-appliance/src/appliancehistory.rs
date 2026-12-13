//! Which orders of a day an appliance may still run, given what is reported: port of
//! `akkudoktoreos/devices/appliancehistory.py`.
//!
//! A run serves one order: one configured cycle of one local day. The reports only say how
//! many runs there were and when some of them started. A history is one possible set of
//! past runs. An order may be planned only if, in every possible history, all past runs can
//! be matched to the other orders.
//!
//! A set of orders (a mask, a choice) is a Python int used as a bit set, here a [`Mask`]
//! of any size; the counts of orders and runs are Python ints ([`Int`]).

use std::collections::BTreeSet;

#[cfg(doc)]
use eos_numeric::MEMORY_BOUND;
use eos_numeric::py;
use eos_time::error::{Kind, PyError};
use eos_time::pyint::BigInt;
use eos_time::pystr;

#[cfg(doc)]
use crate::pynum::list_of_shift;
use crate::pynum::{Int, Mask, reserve};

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
    pub num_orders: Int,
    /// `left`: how many runs are left for the day.
    pub left: Int,
    /// `touched`: orders a past run may have served; only for the strict rule.
    pub touched: Mask,
    /// `safe`: the result of [`safe_choices`], `None` for the strict rule.
    pub safe: Option<Vec<bool>>,
}

impl OpenOrders {
    /// `OpenOrders(num_orders, left)` with the defaults `touched=0` and `safe=None`.
    #[must_use]
    pub fn new(num_orders: Int, left: Int) -> Self {
        Self {
            num_orders,
            left,
            touched: Mask::zero(),
            safe: None,
        }
    }

    /// `allows(choice)`: whether all orders of the choice (bit set) may be run.
    ///
    /// # Errors
    ///
    /// The `IndexError` of `safe[choice]` for a choice beyond `safe`.
    pub fn allows(&self, choice: &Mask) -> Result<bool, PyError> {
        if Int::from(choice.count_ones()) > self.left {
            return Ok(false);
        }
        match &self.safe {
            None => Ok(!choice.intersects(&self.touched)),
            Some(safe) => {
                let index = choice
                    .to_u64()
                    .filter(|&c| i64::try_from(c).is_ok())
                    .ok_or_else(|| {
                        PyError::new(
                            Kind::IndexError,
                            "cannot fit 'int' into an index-sized integer",
                        )
                    })?;
                usize::try_from(index)
                    .ok()
                    .and_then(|index| safe.get(index).copied())
                    .ok_or_else(|| PyError::new(Kind::IndexError, "list index out of range"))
            }
        }
    }

    /// `most()`: how many orders may be run at most.
    #[must_use]
    pub fn most(&self) -> Int {
        match &self.safe {
            None => {
                let free = self.num_orders.sub(&Int::from(self.touched.count_ones()));
                Int::zero().max(self.left.clone().min(free))
            }
            Some(safe) => (0..safe.len() as u64)
                .filter(|&choice| self.allows(&Mask::from_u64(choice)).unwrap_or(false))
                .map(|choice| Int::from(u64::from(choice.count_ones())))
                .max()
                .unwrap_or_else(Int::zero),
        }
    }
}

/// `exact_rule_applies(num_orders)`: whether the exact rule is evaluated for an appliance
/// with this many orders.
///
/// # Errors
///
/// `ValueError("negative shift count")` for a negative number of orders.
pub fn exact_rule_applies(num_orders: &Int) -> Result<bool, PyError> {
    if *num_orders > Int::from(MAX_EXACT_CYCLES) {
        return Ok(false);
    }
    Ok(Mask::shift_one(num_orders)? <= Mask::from_u64(MAX_ORDER_SETS.unsigned_abs()))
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
/// In the order of the reference: `ValueError("negative shift count")` for a negative
/// number of orders; the `MemoryError`s of `1 << num_orders` (see [`Mask::shift_one`]);
/// then `[0] * size` (see [`list_of_shift`]): `OverflowError("cannot fit 'int' into an
/// index-sized integer")` from 63 orders on, `MemoryError` with empty text from 53 orders
/// on (a list of 2**56 bytes or more, which no x86-64 machine maps), and the typed
/// `MemoryError` of the port for 33 to 52 orders (above [`MEMORY_BOUND`] bytes, which the
/// reference gets or not depending on the memory of its machine); then `OverflowError("cannot
/// fit 'int' into an index-sized integer")` for fewer than `-2**63` unknown runs.
pub fn safe_choices(
    num_orders: i64,
    known: &[BTreeSet<Mask>],
    unknown: &Int,
    possible: &BTreeSet<Mask>,
) -> Result<Vec<bool>, PyError> {
    // `size = 1 << num_orders`, then `[0] * size`.
    let size = crate::pynum::list_of_shift(&Int::from(num_orders))?;
    // `[0] * size`: up to MEMORY_BOUND bytes, which this machine may not give.
    #[allow(clippy::cast_possible_truncation)]
    let size_items = size as usize;
    let mut spare = Vec::new();
    reserve(&mut spare, size_items, "[0] * (1 << num_orders)")?;
    spare.resize(size_items, 0_i64);
    // `[...] * min(unknown, num_orders)` in the first pass (`size` is at least 1, and
    // nothing before it in the pass raises): none for a count below 1, `OverflowError`
    // below `-2**63`.
    let unknown = crate::pynum::list_of(&unknown.clone().min(Int::from(num_orders)))?;
    for orders in 0..size {
        let mut options: Vec<u64> = known
            .iter()
            .map(|masks| union_within(masks, orders))
            .collect();
        let further = union_within(possible, orders);
        for _ in 0..unknown {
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
pub fn touched_orders(known: &[BTreeSet<Mask>], unknown: &Int, possible: &BTreeSet<Mask>) -> Mask {
    let further = if unknown.is_zero() {
        None
    } else {
        Some(possible)
    };
    known
        .iter()
        .chain(further)
        .flatten()
        .fold(Mask::zero(), |touched, mask| touched.or(mask))
}

/// `_union_within(masks, orders)`: the union of the masks that lie entirely in `orders`.
///
/// A mask beyond 64 bits has a bit that `orders` (below `2**32`) does not have.
fn union_within(masks: &BTreeSet<Mask>, orders: u64) -> u64 {
    masks
        .iter()
        .filter_map(Mask::to_u64)
        .filter(|&mask| mask & !orders == 0)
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
    num_cycles: &Int,
) -> Result<(Option<Int>, Option<&'static str>), PyError> {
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
            if num_cycles.cmp_f64(count) == Some(std::cmp::Ordering::Less) {
                return Ok((
                    Some(num_cycles.clone()),
                    Some(reason.unwrap_or("above the configured cycles")),
                ));
            }
            return Ok((Some(Int::trunc_f64(count)?), reason));
        }
        reason = Some("invalid");
    }
    Ok(if values.is_empty() {
        (Some(Int::zero()), None)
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
        let possible = BTreeSet::from([Mask::zero()]);
        // 33 to 52 orders: lists of 2**36 to 2**55 bytes, which a machine may give; the
        // port refuses them with its own text, before any list.
        for num_orders in [33, 40, 52] {
            let error = safe_choices(num_orders, &[], &Int::zero(), &possible).unwrap_err();
            assert_eq!(error.kind, Kind::MemoryError);
            assert!(
                error
                    .message
                    .contains("depends on the memory of its machine")
            );
        }
        // From 53 orders on (2**56 bytes) CPython's `MemoryError()` with empty text.
        let error = safe_choices(53, &[], &Int::zero(), &possible).unwrap_err();
        assert_eq!(
            (error.kind, error.message.as_str()),
            (Kind::MemoryError, "")
        );
        // 2**32 items of 8 bytes are exactly the bound: allowed by the check, so only the
        // size is checked here, without the list.
        assert_eq!((1_u64 << 32) * 8, eos_numeric::MEMORY_BOUND);
    }
}
