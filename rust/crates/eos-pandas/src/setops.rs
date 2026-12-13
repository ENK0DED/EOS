//! Set operations of indexes: `Index.union`, `Index.intersection`, the outer join of
//! `Index.join` that arithmetic aligns with, and the combined index of `concat`
//! (`pandas/core/indexes/base.py`, `range.py`, `api.py` of pandas 3.1.1).
//!
//! The labels are unique in every path but the shortcuts for equal and empty indexes;
//! duplicates elsewhere are [`Error::NotPorted`] (`union_with_duplicates`,
//! `_join_non_unique`). A `DatetimeIndex` that differs from the other index is not
//! ported either: its union keeps or infers the `freq`, which needs the offsets of part 2.

use crate::column::Column;
use crate::error::Error;
use crate::index::{Index, Labels, same_label};
use crate::scalar::Scalar;
use crate::series::{argsort, concat_columns};

/// The `sort` argument of `Index.union`: `None` sorts if the labels compare, `False`
/// keeps the order, `True` sorts or raises.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sort {
    /// `sort=None`.
    IfPossible,
    /// `sort=False`.
    No,
    /// `sort=True`.
    Yes,
}

/// A `range` of Python ints: start, stop as the range holds it, step and length.
#[derive(Clone, Copy, Debug)]
struct Range {
    start: i128,
    stop: i128,
    step: i128,
    len: i128,
}

impl Range {
    fn of(index: &Index) -> Option<Self> {
        match index.labels {
            Labels::Range { start, stop, step } => Some(Self {
                start: i128::from(start),
                stop: i128::from(stop),
                step: i128::from(step),
                len: i128::try_from(index.len()).ok()?,
            }),
            Labels::Values(_) => None,
        }
    }

    /// The last label (`range[-1]`), the label before the start for no labels.
    fn last(self) -> Option<i128> {
        self.start
            .checked_add(self.len.checked_sub(1)?.checked_mul(self.step)?)
    }

    /// `range[::-1]`: Python computes the stop of the slice, one step past the last
    /// label.
    fn reversed(self) -> Option<Self> {
        let step = self.step.checked_neg()?;
        let start = self.last()?;
        Some(Self {
            start,
            stop: start
                .checked_add(self.len.checked_sub(1)?.checked_mul(step)?)?
                .checked_add(step)?,
            step,
            len: self.len,
        })
    }

    /// `x in range`.
    fn contains(self, x: i128) -> bool {
        let Some(offset) = x.checked_sub(self.start) else {
            return false;
        };
        let Some(position) = offset.checked_div(self.step) else {
            return false;
        };
        offset.checked_rem(self.step) == Some(0) && (0..self.len).contains(&position)
    }

    /// Returns `RangeIndex(start, stop, step, name)`, [`Error::NotPorted`] past int64.
    fn index(start: i128, stop: i128, step: i128, name: Scalar) -> Result<Index, Error> {
        match (
            i64::try_from(start),
            i64::try_from(stop),
            i64::try_from(step),
        ) {
            (Ok(start), Ok(stop), Ok(step)) => Index::range(start, stop, step, name),
            _ => Err(Error::NotPorted(
                "a RangeIndex whose start, stop or step is past int64".to_owned(),
            )),
        }
    }
}

/// Returns `x // m` of Python (the floor of the quotient) for a divisor that is not 0.
fn floor_div(x: i128, m: i128) -> Option<i128> {
    let q = x.checked_div(m)?;
    let r = x.checked_rem(m)?;
    if r != 0 && ((r < 0) != (m < 0)) {
        q.checked_sub(1)
    } else {
        Some(q)
    }
}

/// Returns `x % m` of Python for a divisor that is not 0.
fn py_mod(x: i128, m: i128) -> Option<i128> {
    x.checked_sub(floor_div(x, m)?.checked_mul(m)?)
}

/// Returns the result of a set operation: `self._shallow_copy(values, name)`, which
/// gives a `RangeIndex` where `self` is one and the int64 labels are a range.
fn wrap(own: &Index, values: Column, name: Scalar) -> Index {
    match (&own.labels, values) {
        (Labels::Range { .. }, Column::Int64(v)) => own.range_shallow_copy(v, name),
        (_, values) => Index::new(values, name),
    }
}

/// Returns `self._get_reconciled_name_object(other)`: `self` with the name both share,
/// `None` if they differ (a `DatetimeIndex` keeps its `freq`).
fn reconciled(own: &Index, other: &Index) -> Index {
    let mut index = own.clone();
    index.name = own.common_name(other);
    index
}

/// Returns whether `Index._can_use_libjoin`: stored labels that increase (no missing
/// label); never for a `RangeIndex`.
fn can_use_libjoin(index: &Index) -> bool {
    matches!(index.labels, Labels::Values(_)) && index.is_monotonic_increasing()
}

/// Refuses a `DatetimeIndex` in the paths that differ from pandas' `freq` rules.
fn refuse_datetimes(a: &Index, b: &Index) -> Result<(), Error> {
    if a.freq.is_some() || b.freq.is_some() || a.class_name() == "DatetimeIndex" {
        return Err(Error::NotPorted(
            "a set operation of DatetimeIndex that differ (freq, part 2)".to_owned(),
        ));
    }
    Ok(())
}

/// Returns the positions `j` of `b` whose label is not in `a`.
fn missing_from(a: &Column, b: &Column) -> Vec<usize> {
    (0..b.len())
        .filter(|&j| !(0..a.len()).any(|i| same_label(a, i, b, j)))
        .collect()
}

/// Returns `Index.union(other, sort)`.
///
/// Equal indexes, or an empty one, give the other with the name both share
/// (`_get_reconciled_name_object`). Two `RangeIndex` give a `RangeIndex` where pandas'
/// `RangeIndex._union` finds one (with `sort=False` only if `self` increases and holds
/// `other`). Else the labels of `self` and then those of `other` it lacks, sorted unless
/// `sort` is [`Sort::No`] (both increasing and `sort` not `No`: the merge of
/// `_outer_indexer`, the same labels sorted).
///
/// # Errors
///
/// [`Error::NotPorted`] for different dtypes, labels that repeat, `DatetimeIndex` that
/// differ, object labels to sort, and labels that do not compare with `sort=True`.
pub fn union(own: &Index, other: &Index, sort: Sort) -> Result<Index, Error> {
    if own.dtype() != other.dtype() {
        return Err(Error::NotPorted(
            "a union of indexes of different dtypes".to_owned(),
        ));
    }
    let shortcut = if other.is_empty() || own.same_labels(other) {
        Some(reconciled(own, other))
    } else if own.is_empty() {
        Some(reconciled(other, own))
    } else {
        None
    };
    if let Some(result) = shortcut {
        return if sort == Sort::Yes {
            sort_index(&result)
        } else {
            Ok(result)
        };
    }
    refuse_datetimes(own, other)?;
    let name = own.common_name(other);
    if let (Some(a), Some(b)) = (Range::of(own), Range::of(other))
        && let Some(result) = range_union(a, b, sort)?
    {
        let mut result = result;
        result.name = name;
        return Ok(result);
    }
    if !own.is_unique() || !other.is_unique() {
        return Err(Error::NotPorted(
            "a union of labels that repeat (union_with_duplicates)".to_owned(),
        ));
    }
    let a = own.column();
    let b = other.column();
    let joined = concat_columns(&a, &b.take_in_range(&missing_from(&a, &b)))?;
    let libjoin = can_use_libjoin(own) && can_use_libjoin(other);
    let sorted = if sort == Sort::No {
        joined
    } else if matches!(joined, Column::Object(_)) && !libjoin {
        return Err(Error::NotPorted(
            "sorting the union of object labels (safe_sort)".to_owned(),
        ));
    } else {
        match argsort(&joined, true) {
            Ok(order) => joined.take_in_range(&order),
            Err(e) if sort == Sort::Yes => return Err(e),
            // `_maybe_try_sort` warns and keeps the order.
            Err(_) => joined,
        }
    };
    Ok(wrap(own, sorted, name))
}

/// `RangeIndex._union` of two `RangeIndex` that are not empty and not equal: the range
/// pandas finds, `None` where it falls back to `Index._union`.
fn range_union(own: Range, other: Range, sort: Sort) -> Result<Option<Index>, Error> {
    let past = || Error::NotPorted("a range union past 128 bits".to_owned());
    let in_self = || -> Option<bool> {
        if other.len > 1 && py_mod(other.step, own.step)? != 0 {
            return Some(false);
        }
        Some(own.contains(other.start) && own.contains(other.last()?))
    };
    if !(sort != Sort::No || (own.step > 0 && in_self().ok_or_else(past)?)) {
        return Ok(None);
    }
    let found = (|| -> Option<Option<(i128, i128, i128)>> {
        let (mut start_s, mut step_s, mut end_s) = (own.start, own.step, own.last()?);
        let (mut start_o, mut step_o, mut end_o) = (other.start, other.step, other.last()?);
        if own.step < 0 {
            (start_s, step_s, end_s) = (end_s, step_s.checked_neg()?, start_s);
        }
        if other.step < 0 {
            (start_o, step_o, end_o) = (end_o, step_o.checked_neg()?, start_o);
        }
        if own.len == 1 && other.len == 1 {
            step_s = own.start.checked_sub(other.start)?.checked_abs()?;
            step_o = step_s;
        } else if own.len == 1 {
            step_s = step_o;
        } else if other.len == 1 {
            step_o = step_s;
        }
        let start_r = start_s.min(start_o);
        let end_r = end_s.max(end_o);
        let range = |step: i128| Some(Some((start_r, end_r.checked_add(step)?, step)));
        if step_o == step_s {
            if py_mod(start_s.checked_sub(start_o)?, step_s)? == 0
                && start_s.checked_sub(end_o)? <= step_s
                && start_o.checked_sub(end_s)? <= step_s
            {
                return range(step_s);
            }
            let half = floor_div(step_s, 2)?;
            if py_mod(step_s, 2)? == 0
                && start_s.checked_sub(start_o)?.checked_abs()? == half
                && end_s.checked_sub(end_o)?.checked_abs()? == half
            {
                return range(half);
            }
        } else if py_mod(step_o, step_s)? == 0 {
            if py_mod(start_o.checked_sub(start_s)?, step_s)? == 0
                && start_o.checked_add(step_s)? >= start_s
                && end_o.checked_sub(step_s)? <= end_s
            {
                return range(step_s);
            }
        } else if py_mod(step_s, step_o)? == 0
            && py_mod(start_s.checked_sub(start_o)?, step_o)? == 0
            && start_s.checked_add(step_o)? >= start_o
            && end_s.checked_sub(step_o)? <= end_o
        {
            return range(step_o);
        }
        Some(None)
    })()
    .ok_or_else(past)?;
    found
        .map(|(start, stop, step)| Range::index(start, stop, step, Scalar::None))
        .transpose()
}

/// Returns `Index.intersection(other)` (`sort=False`).
///
/// Equal indexes give `self` (its unique labels) with the name both share; an empty one
/// gives no labels of the empty side's class (`self[:0]`, else `other[:0]`). Two
/// `RangeIndex` give the range of `RangeIndex._intersection` (the linear Diophantine
/// solution, reversed if both descend). Else the unique labels of `self` that `other`
/// holds, in the order of `self`, a `RangeIndex` where `self` is one and they are a
/// range.
///
/// # Errors
///
/// [`Error::NotPorted`] for different dtypes and `DatetimeIndex` that differ.
pub fn intersection(own: &Index, other: &Index) -> Result<Index, Error> {
    if own.same_labels(other) {
        let mut result = reconciled(own, other);
        if !own.is_unique() {
            result = unique(&result);
        }
        return Ok(result);
    }
    let name = own.common_name(other);
    if own.dtype() != other.dtype() {
        return Err(Error::NotPorted(
            "an intersection of indexes of different dtypes".to_owned(),
        ));
    }
    if own.is_empty() || other.is_empty() {
        let empty = if own.is_empty() { own } else { other };
        let mut result = empty.slice(None, Some(0), None)?;
        result.name = name;
        return Ok(result);
    }
    refuse_datetimes(own, other)?;
    if let (Some(a), Some(b)) = (Range::of(own), Range::of(other)) {
        let mut result = range_intersection(a, b)?;
        result.name = name;
        return Ok(result);
    }
    let a = own.column();
    let b = other.column();
    let kept: Vec<usize> = (0..a.len())
        .filter(|&i| (0..i).all(|k| !same_label(&a, k, &a, i)))
        .filter(|&i| (0..b.len()).any(|j| same_label(&a, i, &b, j)))
        .collect();
    Ok(wrap(own, a.take_in_range(&kept), name))
}

/// `RangeIndex._intersection` of two `RangeIndex` that are not empty.
fn range_intersection(own: Range, other: Range) -> Result<Index, Error> {
    let solved = (|| -> Option<(i128, i128, i128)> {
        let first = if own.step < 0 { own.reversed()? } else { own };
        let second = if other.step < 0 {
            other.reversed()?
        } else {
            other
        };
        let int_low = first.start.max(second.start);
        // The stop as each range holds it: `RangeIndex(0, 5, 2)` keeps 5.
        let int_high = first.stop.min(second.stop);
        if int_high <= int_low {
            return Some((0, 0, 1));
        }
        let (gcd, s) = extended_gcd(first.step, second.step)?;
        if py_mod(first.start.checked_sub(second.start)?, gcd)? != 0 {
            return Some((0, 0, 1));
        }
        let shift = floor_div(
            second
                .start
                .checked_sub(first.start)?
                .checked_mul(first.step)?,
            gcd,
        )?
        .checked_mul(s)?;
        let tmp_start = first.start.checked_add(shift)?;
        let new_step = floor_div(first.step.checked_mul(second.step)?, gcd)?;
        // `min_fitting_element(tmp_start, new_step, int_low)`.
        let step = new_step.checked_abs()?;
        let no_steps =
            floor_div(int_low.checked_sub(tmp_start)?.checked_neg()?, step)?.checked_neg()?;
        let new_start = tmp_start.checked_add(step.checked_mul(no_steps)?)?;
        if !(own.step < 0 && other.step < 0) {
            return Some((new_start, int_high, new_step));
        }
        // `range(new_start, int_high, new_step)[::-1]`, as Python slices a range.
        let span = int_high.checked_sub(new_start)?;
        let len = if span > 0 {
            floor_div(span.checked_add(new_step)?.checked_sub(1)?, new_step)?
        } else {
            0
        };
        let last = new_start.checked_add(len.checked_sub(1)?.checked_mul(new_step)?)?;
        Some((
            last,
            new_start.checked_sub(new_step)?,
            new_step.checked_neg()?,
        ))
    })()
    .ok_or_else(|| Error::NotPorted("a range intersection past 128 bits".to_owned()))?;
    let (start, stop, step) = solved;
    Range::index(start, stop, step, Scalar::None)
}

/// `RangeIndex._extended_gcd(a, b)`: the gcd and the coefficient `s` of `a`.
fn extended_gcd(a: i128, b: i128) -> Option<(i128, i128)> {
    let (mut s, mut old_s) = (0_i128, 1_i128);
    let (mut r, mut old_r) = (b, a);
    while r != 0 {
        let quotient = floor_div(old_r, r)?;
        (old_r, r) = (r, old_r.checked_sub(quotient.checked_mul(r)?)?);
        (old_s, s) = (s, old_s.checked_sub(quotient.checked_mul(s)?)?);
    }
    Some((old_r, old_s))
}

/// Returns `Index.unique()`: the first of each label, in order.
fn unique(index: &Index) -> Index {
    let column = index.column();
    let kept: Vec<usize> = (0..column.len())
        .filter(|&i| (0..i).all(|k| !same_label(&column, k, &column, i)))
        .collect();
    wrap(index, column.take_in_range(&kept), index.name.clone())
}

/// Returns `index.sort_values()` of unique labels.
fn sort_index(index: &Index) -> Result<Index, Error> {
    // `RangeIndex.sort_values` turns a descending range around (`self[::-1]`), also one
    // of one label or none.
    if let Some(range) = Range::of(index)
        && range.step < 0
    {
        let reversed = range
            .reversed()
            .ok_or_else(|| Error::NotPorted("a range past 128 bits".to_owned()))?;
        return Range::index(
            reversed.start,
            reversed.stop,
            reversed.step,
            index.name.clone(),
        );
    }
    let order = argsort(&index.column(), true)?;
    if order.iter().enumerate().all(|(i, &p)| i == p) {
        return Ok(index.clone());
    }
    Ok(index.take_in_range(&order))
}

/// Returns the index that arithmetic aligns two Series on
/// (`Index.join(other, how="outer", sort=True)` of `Series.align`), for indexes that
/// are not equal.
///
/// An empty side gives the other, sorted (`_join_empty`). Increasing labels: two `Index`
/// give the sorted merge with the name of `self` (`_join_monotonic`), a `RangeIndex`
/// with a range gives their [`union`] (`RangeIndex._join_monotonic`). Else the sorted
/// [`union`] with the name of `self` (`_join_via_get_indexer`).
///
/// # Errors
///
/// [`Error::NotPorted`] for different dtypes, labels that repeat, and the paths of
/// [`union`].
pub(crate) fn join_outer(own: &Index, other: &Index) -> Result<Index, Error> {
    if own.is_empty() || other.is_empty() {
        return join_empty(own, other);
    }
    if own.dtype() != other.dtype() {
        return Err(Error::NotPorted(
            "a join of indexes of different dtypes".to_owned(),
        ));
    }
    let increasing = own.is_monotonic_increasing() && other.is_monotonic_increasing();
    if increasing && (own.is_unique() || other.is_unique()) {
        if can_use_libjoin(own) && can_use_libjoin(other) {
            if own.same_labels(other) {
                return Ok(own.clone());
            }
            refuse_datetimes(own, other)?;
            if !own.is_unique() || !other.is_unique() {
                return Err(Error::NotPorted("a join of labels that repeat".to_owned()));
            }
            // `_outer_indexer` and `_wrap_join_result`: `self` or `other` where it holds
            // all labels, else the merged labels; the names of `self`.
            let merged = union(own, other, Sort::IfPossible)?;
            let mut result = if merged.same_labels(own) {
                own.clone()
            } else if merged.same_labels(other) {
                other.clone()
            } else {
                merged
            };
            result.name = own.name.clone();
            return Ok(result);
        }
        if let Labels::Range { .. } = own.labels {
            let as_range = match other.labels {
                Labels::Range { .. } => Some(other.clone()),
                Labels::Values(Column::Int64(ref v)) => {
                    let converted = own.range_shallow_copy(v.clone(), other.name.clone());
                    matches!(converted.labels, Labels::Range { .. }).then_some(converted)
                }
                Labels::Values(_) => None,
            };
            if let Some(range) = as_range {
                if own.same_labels(&range) {
                    return Ok(own.clone());
                }
                return union(own, &range, Sort::IfPossible);
            }
        }
    }
    if own.same_labels(other) && (own.is_unique() || other.is_unique()) && increasing {
        return Ok(own.clone());
    }
    if !own.is_unique() || !other.is_unique() {
        return Err(Error::NotPorted(
            "a join of labels that repeat (_join_non_unique)".to_owned(),
        ));
    }
    let mut result = union(own, other, Sort::Yes)?;
    result.name = own.name.clone();
    Ok(result)
}

/// `_join_empty` of an outer join, sorting with `sort=True`: the side with labels,
/// sorted if it does not increase. (`RangeIndex._join_empty` first makes an int64
/// `Index` beside a `RangeIndex` a range; the reindex of the `RangeIndex` Series does the
/// same, so alignment does not need it.)
fn join_empty(own: &Index, other: &Index) -> Result<Index, Error> {
    // `RangeIndex._join_empty`: int labels of the other side become a `RangeIndex` where
    // they make a range (`_shallow_copy`), which then sorts as a range.
    let other = match (&own.labels, &other.labels) {
        (Labels::Range { .. }, Labels::Values(Column::Int64(values))) => {
            own.range_shallow_copy(values.clone(), other.name.clone())
        }
        _ => other.clone(),
    };
    let side = if other.is_empty() { own } else { &other };
    if side.is_monotonic_increasing() {
        Ok(side.clone())
    } else {
        let order = argsort(&side.column(), true)?;
        Ok(side.take_in_range(&order))
    }
}

/// Returns the index `concat(axis=1)` reindexes the Series to
/// (`_get_combined_index(indexes, intersect, sort=False)`).
///
/// `indexes` are the distinct index objects in order (`_get_distinct_objs`; the caller
/// tells them apart). One index is kept as it is. `inner` intersects them in order.
/// Else `union_indexes`: indexes that are all of the class `Index` are kept if equal,
/// else the unique labels of the first and the new labels of the others in order, with
/// the name they all share (`get_unanimous_names`); others (a `RangeIndex` or
/// `DatetimeIndex` among them) are united in order with `sort=False`.
///
/// # Errors
///
/// [`Error::NotPorted`] for the paths of [`union`] and [`intersection`], and for
/// `DatetimeIndex` that differ (`union_indexes` sorts them).
pub(crate) fn combined_index(indexes: &[&Index], inner: bool) -> Result<Index, Error> {
    let Some((&first, rest)) = indexes.split_first() else {
        return Ok(Index::default_range(0));
    };
    if rest.is_empty() {
        return Ok(first.clone());
    }
    if inner {
        let mut index = first.clone();
        for &other in rest {
            index = intersection(&index, other)?;
        }
        return Ok(index);
    }
    let plain = indexes.iter().all(|i| i.class_name() == "Index");
    if !plain {
        let datetimes = indexes
            .iter()
            .filter(|i| i.class_name() == "DatetimeIndex")
            .count();
        if datetimes == indexes.len() && !rest.iter().all(|i| i.same_labels(first)) {
            return Err(Error::NotPorted(
                "a concat of DatetimeIndex that differ (sorted union, freq)".to_owned(),
            ));
        }
        if datetimes > 1 && datetimes < indexes.len() {
            return Err(Error::NotPorted(
                "a concat of DatetimeIndex and other indexes (as object)".to_owned(),
            ));
        }
        let sort = if datetimes == indexes.len() {
            Sort::IfPossible
        } else {
            Sort::No
        };
        let mut index = first.clone();
        for &other in rest {
            index = union(&index, other, sort)?;
        }
        return Ok(index);
    }
    let mut index = if rest.iter().all(|i| i.same_labels(first)) {
        first.clone()
    } else {
        if rest.iter().any(|i| i.dtype() != first.dtype()) {
            return Err(Error::NotPorted(
                "a concat of indexes of different dtypes".to_owned(),
            ));
        }
        let mut labels = unique(first).column();
        for &other in rest {
            let theirs = unique(other).column();
            let new = missing_from(&labels, &theirs);
            labels = concat_columns(&labels, &theirs.take_in_range(&new))?;
        }
        Index::new(labels, first.name.clone())
    };
    let shared = rest.iter().all(|i| i.name.table_eq(&first.name));
    if !shared {
        index.name = Scalar::None;
    }
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// pandas unites `RangeIndex(-2**63, -2**63 + 1)` and `RangeIndex(1, 2)` to
    /// `RangeIndex(-2**63, 2**63 + 2, 2**63 + 1)`, whose stop and step are past int64.
    #[test]
    fn a_union_of_ranges_past_int64_is_not_ported() {
        let joined = Index::range(i64::MIN, -9_223_372_036_854_775_807, 1, Scalar::None)
            .and_then(|a| Index::range(1, 2, 1, Scalar::None).and_then(|b| join_outer(&a, &b)));
        assert!(matches!(joined, Err(Error::NotPorted(_))), "{joined:?}");
    }
}
