//! The labels of a Series or of an axis of a DataFrame: `RangeIndex`, `Index` and the
//! zone-free `DatetimeIndex` (`pandas/core/indexes/`).

use crate::column::{Column, Dtype};
use crate::error::Error;
use crate::scalar::Scalar;

/// The labels themselves.
#[derive(Clone, Debug, PartialEq)]
pub enum Labels {
    /// `RangeIndex(start, stop, step)`: int64 labels that pandas does not store.
    Range {
        /// The first label.
        start: i64,
        /// The end, not included.
        stop: i64,
        /// The distance of two labels (not 0).
        step: i64,
    },
    /// Stored labels: an `Index` of their dtype, a `DatetimeIndex` for `datetime64`.
    Values(Column),
}

/// An Index of pandas.
///
/// The class follows the labels: [`Labels::Range`] is a `RangeIndex`, stored
/// `datetime64` labels a `DatetimeIndex`, all other stored labels an `Index`. A
/// zone-aware `DatetimeIndex` (part 2 of the port) is a `datetime64` column with a
/// zone, so it takes the same place.
#[derive(Clone, Debug)]
pub struct Index {
    /// The labels.
    pub labels: Labels,
    /// `Index.name`.
    pub name: Scalar,
    /// `DatetimeIndex.freqstr`, `None` for other classes.
    pub freq: Option<String>,
    /// pandas' `Index._id`: one for an Index and its views (a clone here, as
    /// `Series.copy()` takes a view of the index), another for every new Index. `concat`
    /// counts an index of one `_id` once ([`Index::is_`]).
    id: u64,
}

/// Indexes are equal by their labels, name and `freq`, not by `_id`.
impl PartialEq for Index {
    fn eq(&self, other: &Self) -> bool {
        self.labels == other.labels && self.name == other.name && self.freq == other.freq
    }
}

/// Returns a new `_id`.
fn fresh_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// Returns `len(range(start, stop, step))`, 0 for the step 0 that `range` refuses.
#[must_use]
pub fn range_len(start: i64, stop: i64, step: i64) -> usize {
    let (start, stop, step) = (i128::from(start), i128::from(stop), i128::from(step));
    // Sums of three i64 values and quotients by a nonzero i64 fit in i128.
    #[allow(clippy::arithmetic_side_effects)]
    let n = match step.cmp(&0) {
        std::cmp::Ordering::Greater => (stop - start + step - 1).div_euclid(step),
        std::cmp::Ordering::Less => (start - stop - step - 1).div_euclid(-step),
        std::cmp::Ordering::Equal => 0,
    };
    usize::try_from(n.max(0)).unwrap_or(usize::MAX)
}

/// Returns `start + i * step`, the label at position `i` of a range, `None` past int64.
fn range_at(start: i64, step: i64, i: usize) -> Option<i64> {
    let i = i128::try_from(i).ok()?;
    let label = i
        .checked_mul(i128::from(step))?
        .checked_add(i128::from(start))?;
    i64::try_from(label).ok()
}

impl Index {
    /// Returns `RangeIndex(start, stop, step, name=name)`.
    ///
    /// # Errors
    ///
    /// `ValueError("Step must not be zero")`, as pandas raises it.
    pub fn range(start: i64, stop: i64, step: i64, name: Scalar) -> Result<Self, Error> {
        if step == 0 {
            return Err(Error::Value("Step must not be zero".to_owned()));
        }
        Ok(Self::stepped(start, stop, step, name))
    }

    /// Returns `RangeIndex(start, stop, step, name=name)` of a step the caller knows is
    /// not 0.
    fn stepped(start: i64, stop: i64, step: i64, name: Scalar) -> Self {
        Self {
            labels: Labels::Range { start, stop, step },
            name,
            freq: None,
            id: fresh_id(),
        }
    }

    /// Returns the default index of `n` values: `RangeIndex(0, n)` without a name.
    #[must_use]
    pub fn default_range(n: usize) -> Self {
        Self::stepped(0, i64::try_from(n).unwrap_or(i64::MAX), 1, Scalar::None)
    }

    /// Returns `Index.is_(other)`: whether both are the same Index or views of it (one
    /// `_id`).
    #[must_use]
    pub fn is_(&self, other: &Self) -> bool {
        self.id == other.id
    }

    /// Returns an Index of stored labels.
    #[must_use]
    pub fn new(values: Column, name: Scalar) -> Self {
        Self {
            labels: Labels::Values(values),
            name,
            freq: None,
            id: fresh_id(),
        }
    }

    /// Returns the class name: `RangeIndex`, `DatetimeIndex` or `Index`.
    #[must_use]
    pub fn class_name(&self) -> &'static str {
        match &self.labels {
            Labels::Range { .. } => "RangeIndex",
            Labels::Values(Column::Datetime64(..)) => "DatetimeIndex",
            Labels::Values(_) => "Index",
        }
    }

    /// Returns the number of labels.
    #[must_use]
    pub fn len(&self) -> usize {
        match &self.labels {
            Labels::Range { start, stop, step } => range_len(*start, *stop, *step),
            Labels::Values(column) => column.len(),
        }
    }

    /// Returns whether there are no labels.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the dtype of the labels (`int64` for a `RangeIndex`).
    #[must_use]
    pub fn dtype(&self) -> Dtype {
        match &self.labels {
            Labels::Range { .. } => Dtype::Int64,
            Labels::Values(column) => column.dtype(),
        }
    }

    /// Returns the labels as a column (a `RangeIndex` as int64 values).
    #[must_use]
    pub fn column(&self) -> Column {
        match &self.labels {
            Labels::Range { start, step, .. } => Column::Int64(
                (0..self.len())
                    .map_while(|i| range_at(*start, *step, i))
                    .collect(),
            ),
            Labels::Values(column) => column.clone(),
        }
    }

    /// Returns the label at position `i` as `index[i]` returns it: a Python int of a
    /// `RangeIndex`, the element of the column otherwise.
    ///
    /// # Errors
    ///
    /// `IndexError("index 5 is out of bounds for axis 0 with size 5")` for a position
    /// past the end; [`Error::NotPorted`] for a `DatetimeIndex` (its labels are
    /// `Timestamp`s).
    pub fn label(&self, i: usize) -> Result<Scalar, Error> {
        match &self.labels {
            Labels::Range { start, step, .. } => match range_at(*start, *step, i) {
                Some(label) if i < self.len() => Ok(Scalar::Int(label)),
                _ => Err(Error::Index(format!(
                    "index {i} is out of bounds for axis 0 with size {}",
                    self.len()
                ))),
            },
            Labels::Values(column) => column.get(i),
        }
    }

    /// Returns whether the label at `i` equals `label` as a lookup compares them.
    #[must_use]
    pub fn label_eq(&self, i: usize, label: &Scalar) -> bool {
        match &self.labels {
            Labels::Range { start, step, .. } => match range_at(*start, *step, i) {
                Some(value) if i < self.len() => Column::Int64(vec![value]).label_eq(0, label),
                _ => false,
            },
            Labels::Values(column) => column.label_eq(i, label),
        }
    }

    /// Returns the positions of a label, in order.
    #[must_use]
    pub fn positions(&self, label: &Scalar) -> Vec<usize> {
        (0..self.len())
            .filter(|&i| self.label_eq(i, label))
            .collect()
    }

    /// Returns the rows of `self.join(other, how="left")` (`sort=False`): for each label
    /// of `self` in order every position of `other` with that label, in their order, or
    /// `None` once if `other` lacks it. `_join_monotonic`, `_join_non_unique` and
    /// `_join_via_get_indexer` give these rows for labels of one dtype.
    #[must_use]
    pub fn left_join_rows(&self, other: &Self) -> Vec<Option<usize>> {
        let mine = self.column();
        let theirs = other.column();
        let mut rows = Vec::with_capacity(mine.len());
        for i in 0..mine.len() {
            let before = rows.len();
            rows.extend(
                (0..theirs.len())
                    .filter(|&j| same_label(&mine, i, &theirs, j))
                    .map(Some),
            );
            if rows.len() == before {
                rows.push(None);
            }
        }
        rows
    }

    /// Returns the position of every label of `labels` in this index, `None` where it is
    /// missing: `Index.get_indexer` of a unique index.
    #[must_use]
    pub fn indexer(&self, labels: &Self) -> Vec<Option<usize>> {
        let mine = self.column();
        let theirs = labels.column();
        (0..theirs.len())
            .map(|j| {
                (0..mine.len()).find(|&i| match theirs.get(j) {
                    Ok(label) => mine.label_eq(i, &label),
                    Err(_) => same_label(&mine, i, &theirs, j),
                })
            })
            .collect()
    }

    /// Returns `Index.is_unique`.
    #[must_use]
    pub fn is_unique(&self) -> bool {
        match &self.labels {
            Labels::Range { .. } => true,
            Labels::Values(column) => {
                let n = column.len();
                (0..n).all(|i| (0..i).all(|j| !same_label(column, i, column, j)))
            }
        }
    }

    /// Returns `Index.is_monotonic_increasing`: every label at least the one before, no
    /// missing label (a missing label makes it false).
    #[must_use]
    pub fn is_monotonic_increasing(&self) -> bool {
        match &self.labels {
            Labels::Range { step, .. } => *step > 0 || self.len() <= 1,
            Labels::Values(column) => {
                let n = column.len();
                (0..n).all(|i| !column.is_na(i))
                    && (1..n).all(|i| {
                        matches!(
                            compare(column, i.saturating_sub(1), i),
                            Some(std::cmp::Ordering::Less | std::cmp::Ordering::Equal)
                        )
                    })
            }
        }
    }

    /// Returns `Index.is_monotonic_decreasing`.
    #[must_use]
    pub fn is_monotonic_decreasing(&self) -> bool {
        match &self.labels {
            Labels::Range { step, .. } => *step < 0 || self.len() <= 1,
            Labels::Values(column) => {
                let n = column.len();
                (0..n).all(|i| !column.is_na(i))
                    && (1..n).all(|i| {
                        matches!(
                            compare(column, i.saturating_sub(1), i),
                            Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
                        )
                    })
            }
        }
    }

    /// Returns the labels at `positions` (`Index.take`). A `RangeIndex` stays one where
    /// the labels taken are a range (`RangeIndex._shallow_copy`): one label, or two or
    /// more with one nonzero distance; no label gives `RangeIndex(0, 0)`. A
    /// `DatetimeIndex` keeps or infers its `freq` as [`Series::take`](crate::Series::take)
    /// does: positions of one step give the `freq` times the step.
    ///
    /// # Errors
    ///
    /// `IndexError("index 3 is out of bounds for axis 0 with size 3")` for the first
    /// position past the end.
    pub fn take(&self, positions: &[usize]) -> Result<Self, Error> {
        if let Some(&p) = positions.iter().find(|&&p| p >= self.len()) {
            return Err(Error::Index(format!(
                "index {p} is out of bounds for axis 0 with size {}",
                self.len()
            )));
        }
        // The path of `Series.take`: a `DatetimeIndex` keeps or infers its `freq`.
        Ok(self.take_in_range(positions))
    }

    /// Returns the labels at `positions`, which the caller computed from this index: a
    /// position past the end is left out.
    pub(crate) fn take_in_range(&self, positions: &[usize]) -> Self {
        match &self.labels {
            Labels::Range { start, step, .. } => {
                let n = self.len();
                let taken: Vec<i64> = positions
                    .iter()
                    .filter(|&&p| p < n)
                    .filter_map(|&p| range_at(*start, *step, p))
                    .collect();
                self.range_shallow_copy(taken, self.name.clone())
            }
            Labels::Values(column) => {
                let mut taken = Self::new(column.take_in_range(positions), self.name.clone());
                taken.freq = self.freq.as_deref().and_then(|f| take_freq(f, positions));
                taken
            }
        }
    }

    /// Returns the labels where `mask` is true, which the caller checked is as long as
    /// the index. A `DatetimeIndex` keeps its `freq` where the labels kept are one run
    /// (`maybe_booleans_to_slice`), else it has none.
    pub(crate) fn masked(&self, mask: &[bool]) -> Self {
        let positions = crate::column::mask_positions(mask);
        let mut kept = self.take_in_range(&positions);
        if let Some(freq) = &self.freq {
            let run = positions
                .windows(2)
                .all(|w| matches!(w, [a, b] if a.checked_add(1) == Some(*b)));
            kept.freq = run.then(|| freq.clone());
        }
        kept
    }

    /// Returns `RangeIndex._shallow_copy(values, name)` of int64 labels for a
    /// `RangeIndex`: no labels give `RangeIndex(0, 0)`, one label `v` gives
    /// `RangeIndex(v, v + step, step)` with the step of `self` (the stop computed in
    /// int64, so it wraps like numpy: `2**63 - 1` gives the stop `-2**63`), labels of one
    /// step other than 0 a `RangeIndex` (`maybe_sequence_to_range`), others an `Index` of
    /// int64.
    #[must_use]
    pub fn range_shallow_copy(&self, values: Vec<i64>, name: Scalar) -> Self {
        let step = match &self.labels {
            Labels::Range { step, .. } => *step,
            Labels::Values(_) => 1,
        };
        match values.as_slice() {
            [] => return Self::stepped(0, 0, 1, name),
            [only] => return Self::stepped(*only, only.wrapping_add(step), step, name),
            _ => {}
        }
        match sequence_to_range(&values) {
            Some((first, stop, diff)) => Self::stepped(first, stop, diff, name),
            None => Self::new(Column::Int64(values), name),
        }
    }

    /// Returns `index[start:stop:step]`: of a `RangeIndex` the range sliced like
    /// Python's `range` (`range(4)[3:1]` is `range(3, 1)`), of others the labels at the
    /// positions of the slice.
    ///
    /// # Errors
    ///
    /// `ValueError("slice step cannot be zero")`.
    pub fn slice(
        &self,
        start: Option<i64>,
        stop: Option<i64>,
        step: Option<i64>,
    ) -> Result<Self, Error> {
        match &self.labels {
            Labels::Range {
                start: first,
                step: own,
                ..
            } => {
                let (i, j, k) = slice_indices(start, stop, step, self.len())?;
                let at = |p: i64| p.saturating_mul(*own).saturating_add(*first);
                Ok(Self::stepped(
                    at(i),
                    at(j),
                    k.saturating_mul(*own),
                    self.name.clone(),
                ))
            }
            Labels::Values(column) => {
                let positions = crate::series::slice_positions(start, stop, step, self.len())?;
                let mut sliced = Self::new(column.take_in_range(&positions), self.name.clone());
                // `_get_getitem_freq` of a slice: the freq times the step.
                sliced.freq = match step {
                    None | Some(1) => self.freq.clone(),
                    Some(k) => self.freq.as_deref().and_then(|f| freq_times(f, k)),
                };
                Ok(sliced)
            }
        }
    }

    /// Returns the labels where `mask` is true (`index[mask]`).
    ///
    /// # Errors
    ///
    /// `IndexError` if `mask` is not as long as the index: pandas' text
    /// (`"Boolean index has wrong length: 1 instead of 3"`) for a `RangeIndex` and labels
    /// of `str`, datetime64 or timedelta64, numpy's for the others.
    pub fn filter(&self, mask: &[bool]) -> Result<Self, Error> {
        match &self.labels {
            // pandas checks the mask of a RangeIndex and of extension arrays (`str`,
            // datetime64, timedelta64); numpy that of the others.
            Labels::Range { .. }
            | Labels::Values(Column::Str(_) | Column::Datetime64(..) | Column::Timedelta64(..)) => {
                crate::column::check_mask(mask, self.len())?;
            }
            Labels::Values(column) => {
                column.filter(mask)?;
            }
        }
        Ok(self.masked(mask))
    }

    /// Returns `Index.equals`: the same labels in the same order, NaN equal to NaN;
    /// names and the class do not count.
    ///
    /// The kind is pandas's: `np.bool_` ([`Scalar::NpBool`]) where `array_equivalent`
    /// compares a float64 Index with a numeric one of the same nonzero length
    /// (`((left == right) | (isna(left) & isna(right))).all()`), a Python bool
    /// ([`Scalar::Bool`]) otherwise: for the same object, other lengths, no labels, an
    /// Index that is not float64, and an object or `str` Index on either side.
    #[must_use]
    pub fn equals(&self, other: &Self) -> Scalar {
        let equal = self.same_labels(other);
        let numpy = !self.is_(other)
            && self.len() == other.len()
            && !self.is_empty()
            && self.dtype() == Dtype::Float64
            && !matches!(other.dtype(), Dtype::Object | Dtype::Str);
        if numpy {
            Scalar::NpBool(equal)
        } else {
            Scalar::Bool(equal)
        }
    }

    /// Returns whether `Index.equals` is true.
    #[must_use]
    pub(crate) fn same_labels(&self, other: &Self) -> bool {
        if self.len() != other.len() {
            return false;
        }
        let a = self.column();
        let b = other.column();
        if a.dtype().is_numeric() != b.dtype().is_numeric()
            && a.dtype() != Dtype::Object
            && b.dtype() != Dtype::Object
        {
            return false;
        }
        if a.dtype() != b.dtype() && a.dtype().is_numeric() && b.dtype().is_numeric() {
            // numpy's `==` of two dtypes: float64 if either is, else int64 (bools as 0
            // and 1); NaN only meets NaN of two float columns, which have one dtype.
            return (0..a.len()).all(|i| numeric_eq(&a, &b, i));
        }
        (0..a.len()).all(|i| same_label(&a, i, &b, i))
    }

    /// Returns the name both indexes share, `None` if they differ
    /// (`ops.get_op_result_name`, `Index._get_reconciled_name_object`).
    #[must_use]
    pub fn common_name(&self, other: &Self) -> Scalar {
        if self.name.table_eq(&other.name) {
            self.name.clone()
        } else {
            Scalar::None
        }
    }
}

/// Returns the `freq` of `DatetimeIndex.take(positions)`: kept for none or one position,
/// times the step where the positions step evenly (`maybe_indices_to_slice`), else none.
fn take_freq(freq: &str, positions: &[usize]) -> Option<String> {
    let [first, second, ..] = positions else {
        return Some(freq.to_owned());
    };
    let signed = |p: usize| i64::try_from(p).ok();
    let step = signed(*second)?.checked_sub(signed(*first)?)?;
    let even = positions.windows(2).all(|w| match w {
        [a, b] => {
            signed(*b)
                .zip(signed(*a))
                .and_then(|(b, a)| b.checked_sub(a))
                == Some(step)
        }
        _ => false,
    });
    (even && step != 0)
        .then(|| freq_times(freq, step))
        .flatten()
}

/// Returns `k * offset` as `freqstr` writes it: the multiple before the rule code, left
/// out for 1 (`"h"` times 2 is `"2h"`, `"15min"` times -3 is `"-45min"`).
fn freq_times(freq: &str, k: i64) -> Option<String> {
    let digits = freq
        .char_indices()
        .find(|&(i, c)| !(c.is_ascii_digit() || (i == 0 && c == '-')))
        .map_or(freq.len(), |(i, _)| i);
    let (count, code) = freq.split_at(digits);
    let n = match count {
        "" => 1,
        "-" => -1,
        _ => count.parse::<i64>().ok()?,
    };
    let m = n.checked_mul(k)?;
    Some(if m == 1 {
        code.to_owned()
    } else {
        format!("{m}{code}")
    })
}

/// Returns the range a sequence of ints is (`maybe_sequence_to_range`), `None` if the
/// distances are not all one nonzero step.
fn sequence_to_range(values: &[i64]) -> Option<(i64, i64, i64)> {
    let (&first, &second, &last) = (values.first()?, values.get(1)?, values.last()?);
    let diff = second.checked_sub(first)?;
    if diff == 0 {
        return None;
    }
    if values.windows(2).any(|w| match w {
        [a, b] => b.checked_sub(*a) != Some(diff),
        _ => true,
    }) {
        return None;
    }
    let stop = last.checked_add(diff)?;
    if range_len(first, stop, diff) == values.len() {
        Some((first, stop, diff))
    } else {
        None
    }
}

/// Returns numpy's `a[i] == b[i]` of two numeric columns of different dtypes: as float64
/// if either is float64, else as int64.
#[allow(clippy::cast_precision_loss)]
fn numeric_eq(a: &Column, b: &Column, i: usize) -> bool {
    fn float(column: &Column, i: usize) -> Option<f64> {
        match column {
            Column::Float64(v) => v.get(i).copied(),
            Column::Int64(v) => v.get(i).map(|&x| x as f64),
            Column::Bool(v) => v.get(i).map(|&x| f64::from(u8::from(x))),
            _ => None,
        }
    }
    fn int(column: &Column, i: usize) -> Option<i64> {
        match column {
            Column::Int64(v) => v.get(i).copied(),
            Column::Bool(v) => v.get(i).map(|&x| i64::from(x)),
            _ => None,
        }
    }
    if matches!(a, Column::Float64(_)) || matches!(b, Column::Float64(_)) {
        matches!((float(a, i), float(b, i)), (Some(x), Some(y)) if x == y)
    } else {
        matches!((int(a, i), int(b, i)), (Some(x), Some(y)) if x == y)
    }
}

/// Returns whether two labels are the same for a hash table: equal values, NaN equal to
/// NaN, numbers equal across int and float.
#[must_use]
pub fn same_label(a: &Column, i: usize, b: &Column, j: usize) -> bool {
    match (a, b) {
        (Column::Datetime64(ua, va), Column::Datetime64(ub, vb))
        | (Column::Timedelta64(ua, va), Column::Timedelta64(ub, vb)) => {
            ua == ub && va.get(i).is_some_and(|x| Some(x) == vb.get(j))
        }
        (Column::Datetime64(..) | Column::Timedelta64(..), _)
        | (_, Column::Datetime64(..) | Column::Timedelta64(..)) => false,
        _ => match b.get(j) {
            Ok(label) => a.label_eq(i, &label),
            Err(_) => false,
        },
    }
}

/// Compares the labels at `i` and `j` of one column: numbers and times by value (the
/// numbers of an object column as Python compares them, ints exactly), strings by code
/// points. `None` if they cannot be ordered (NaN, mixed types, a
/// position past the end).
#[must_use]
pub fn compare(column: &Column, i: usize, j: usize) -> Option<std::cmp::Ordering> {
    fn pair<T>(v: &[T], i: usize, j: usize) -> Option<(&T, &T)> {
        Some((v.get(i)?, v.get(j)?))
    }
    match column {
        Column::Float64(v) => pair(v, i, j).and_then(|(a, b)| a.partial_cmp(b)),
        Column::Int64(v) | Column::Datetime64(_, v) | Column::Timedelta64(_, v) => {
            pair(v, i, j).map(|(a, b)| a.cmp(b))
        }
        Column::Bool(v) => pair(v, i, j).map(|(a, b)| a.cmp(b)),
        Column::Str(v) => match pair(v, i, j)? {
            (Some(a), Some(b)) => Some(a.cmp(b)),
            _ => None,
        },
        Column::Object(v) => match pair(v, i, j)? {
            (Scalar::Str(a), Scalar::Str(b)) => Some(a.cmp(b)),
            // Python ints exactly, also against floats ([`Scalar::number_cmp`]).
            (a, b) => a.number_cmp(b),
        },
    }
}

/// Returns `slice(start, stop, step).indices(len)` of Python: the bounds made positive
/// and clamped to `0..=len` (`-1..=len - 1` for a negative step), the defaults for `None`.
///
/// # Errors
///
/// `ValueError("slice step cannot be zero")`.
pub fn slice_indices(
    start: Option<i64>,
    stop: Option<i64>,
    step: Option<i64>,
    len: usize,
) -> Result<(i64, i64, i64), Error> {
    let step = step.unwrap_or(1);
    if step == 0 {
        return Err(Error::Value("slice step cannot be zero".to_owned()));
    }
    let n = i64::try_from(len).unwrap_or(i64::MAX);
    let adjust = |v: Option<i64>, default: i64, low: i64, high: i64| -> i64 {
        match v {
            None => default,
            Some(v) => {
                let v = if v < 0 { v.saturating_add(n) } else { v };
                v.clamp(low, high)
            }
        }
    };
    let (start, stop) = if step > 0 {
        (adjust(start, 0, 0, n), adjust(stop, n, 0, n))
    } else {
        let last = n.saturating_sub(1);
        (adjust(start, last, -1, last), adjust(stop, -1, -1, last))
    };
    Ok((start, stop, step))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Index.equals` returns `True` for the same object before it compares
    /// (`self.is_(other)`), a Python bool also for a float64 Index; another float64
    /// Index of the same labels gives `np.True_` (pandas 3.1.2).
    #[test]
    fn equals_of_the_same_object_is_a_python_bool() {
        let floats = Index::new(Column::Float64(vec![f64::NAN, 1.0]), Scalar::None);
        let copy = Index::new(Column::Float64(vec![f64::NAN, 1.0]), Scalar::None);
        assert_eq!(floats.equals(&floats), Scalar::Bool(true));
        assert_eq!(floats.equals(&copy), Scalar::NpBool(true));
    }
}
