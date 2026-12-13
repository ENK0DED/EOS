//! `pandas.Series`: construction, selection, alignment, arithmetic and the element-wise
//! methods the reference uses (`pandas/core/series.py`, `generic.py`, `ops/`).

use crate::column::{Column, Dtype, promote};
use crate::error::Error;
use crate::index::{Index, Labels, compare, same_label, slice_indices};
use crate::nanops::{self, Extreme};
use crate::scalar::{Scalar, str_repr};
use eos_numeric::npsort;

/// A Series: values, their labels and a name.
#[derive(Clone, Debug, PartialEq)]
pub struct Series {
    /// The values.
    pub values: Column,
    /// The labels, one per value.
    pub index: Index,
    /// `Series.name`.
    pub name: Scalar,
    /// The step in elements between two values in pandas' array: 1 for values next to
    /// each other (what a new array has), another number for a view of other values
    /// (`Series.iloc[::2]`, a column of a block in C order). numpy reduces a view whose
    /// step is not 1 with another loop ([`Series::max`]).
    pub stride: isize,
}

/// What `Series.loc[label]` returns.
#[derive(Clone, Debug, PartialEq)]
pub enum Located {
    /// The value of a label that occurs once.
    Value(Scalar),
    /// The values of a label that occurs more than once, as a Series.
    Series(Series),
}

/// A binary operator of the arithmetic and comparison methods.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinaryOp {
    /// `+`
    Add,
    /// `-`
    Sub,
    /// `*`
    Mul,
    /// `/`
    Div,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `==`
    Eq,
    /// `!=`
    Ne,
    /// `&`
    And,
    /// `|`
    Or,
}

impl BinaryOp {
    /// Returns the operator of Python's symbol (`"+"`, `"<="`, `"&"`).
    #[must_use]
    pub fn from_symbol(symbol: &str) -> Option<Self> {
        Some(match symbol {
            "+" => Self::Add,
            "-" => Self::Sub,
            "*" => Self::Mul,
            "/" => Self::Div,
            "<" => Self::Lt,
            "<=" => Self::Le,
            ">" => Self::Gt,
            ">=" => Self::Ge,
            "==" => Self::Eq,
            "!=" => Self::Ne,
            "&" => Self::And,
            "|" => Self::Or,
            _ => return None,
        })
    }

    /// Returns whether the operator compares.
    #[must_use]
    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            Self::Lt | Self::Le | Self::Gt | Self::Ge | Self::Eq | Self::Ne
        )
    }

    /// Returns whether the operator is a logical one.
    #[must_use]
    pub fn is_logical(self) -> bool {
        matches!(self, Self::And | Self::Or)
    }
}

/// The other operand of a binary operator.
#[derive(Clone, Debug, PartialEq)]
pub enum Operand {
    /// Another Series.
    Series(Series),
    /// A number (Python or numpy scalar).
    Scalar(Scalar),
}

/// Returns the column that pandas infers from Python values (`lib.maybe_convert_objects`
/// as `Series(list)` and `Index(list)` use it, with pandas 3's `str` for text):
/// only ints `int64`; ints, floats and `None` `float64` (`None` is NaN); only bools
/// `bool`; only strings and missing values `str`; nothing, only `None`, or a mix
/// `object`.
#[must_use]
pub fn infer_column(values: Vec<Scalar>) -> Column {
    if values.is_empty() || values.iter().all(|v| matches!(v, Scalar::None)) {
        return Column::Object(values);
    }
    let all = |f: fn(&Scalar) -> bool| values.iter().all(f);
    if all(|v| matches!(v, Scalar::Int(_) | Scalar::NpInt64(_))) {
        return Column::Int64(values.iter().filter_map(Scalar::as_int).collect());
    }
    if all(|v| {
        matches!(
            v,
            Scalar::Int(_)
                | Scalar::NpInt64(_)
                | Scalar::Float(_)
                | Scalar::NpFloat64(_)
                | Scalar::None
        )
    }) {
        return Column::Float64(
            values
                .iter()
                .map(|v| v.as_number().unwrap_or(f64::NAN))
                .collect(),
        );
    }
    if all(Scalar::is_bool) {
        return Column::Bool(
            values
                .iter()
                .map(|v| matches!(v, Scalar::Bool(true) | Scalar::NpBool(true)))
                .collect(),
        );
    }
    if all(|v| matches!(v, Scalar::Str(_)) || v.is_na()) {
        return Column::Str(
            values
                .into_iter()
                .map(|v| match v {
                    Scalar::Str(s) => Some(s),
                    _ => None,
                })
                .collect(),
        );
    }
    Column::Object(values)
}

/// Normalizes a position counted from the end (`-1` is the last).
fn position(i: i64, len: usize) -> Option<usize> {
    let len_i = i64::try_from(len).ok()?;
    let p = if i < 0 { i.checked_add(len_i)? } else { i };
    if p < 0 || p >= len_i {
        None
    } else {
        usize::try_from(p).ok()
    }
}

/// Returns the positions of Python's slice `start:stop:step` over `len` items.
///
/// # Errors
///
/// `ValueError("slice step cannot be zero")`.
pub fn slice_positions(
    start: Option<i64>,
    stop: Option<i64>,
    step: Option<i64>,
    len: usize,
) -> Result<Vec<usize>, Error> {
    let (start, stop, step) = slice_indices(start, stop, step, len)?;
    let mut positions = Vec::new();
    let mut i = start;
    while (step > 0 && i < stop) || (step < 0 && i > stop) {
        positions.push(usize::try_from(i).unwrap_or(0));
        match i.checked_add(step) {
            Some(next) => i = next,
            None => break,
        }
    }
    Ok(positions)
}

/// Returns the list repr of labels as `KeyError` shows them (`[5, 'a']`).
fn labels_repr(labels: &[Scalar]) -> String {
    let parts: Vec<String> = labels.iter().map(Scalar::repr).collect();
    format!("[{}]", parts.join(", "))
}

/// Returns `repr(Index)` of a short Index of ints or strings, as the `KeyError` of
/// `loc` shows it; `None` for other labels.
fn index_repr(labels: &[Scalar], dtype: &str, name: &Scalar) -> Option<String> {
    if labels
        .iter()
        .any(|l| !matches!(l, Scalar::Int(_) | Scalar::NpInt64(_) | Scalar::Str(_)))
    {
        return None;
    }
    let name = match name {
        Scalar::None => String::new(),
        name => format!(", name={}", name.repr()),
    };
    Some(format!(
        "Index({}, dtype='{dtype}'{name})",
        labels_repr(labels)
    ))
}

impl Series {
    /// Returns `pd.Series(values, index=index, name=name)`.
    ///
    /// # Errors
    ///
    /// `ValueError("Length of values (2) does not match length of index (3)")`.
    pub fn new(values: Column, index: Option<Index>, name: Scalar) -> Result<Self, Error> {
        let index = index.unwrap_or_else(|| Index::default_range(values.len()));
        if index.len() != values.len() {
            return Err(Error::Value(format!(
                "Length of values ({}) does not match length of index ({})",
                values.len(),
                index.len()
            )));
        }
        Ok(Self {
            values,
            index,
            name,
            stride: 1,
        })
    }

    /// Returns the number of values.
    #[must_use]
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Returns whether there are no values (`Series.empty`).
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Returns the Series with other values and the same index and name.
    #[must_use]
    pub fn with_values(&self, values: Column) -> Self {
        Self {
            values,
            index: self.index.clone(),
            name: self.name.clone(),
            stride: 1,
        }
    }

    /// Returns the values at `positions` with their labels (`Series.take`).
    ///
    /// # Errors
    ///
    /// `IndexError("indices are out-of-bounds")` for a position past the end.
    pub fn take(&self, positions: &[usize]) -> Result<Self, Error> {
        if positions.iter().any(|&p| p >= self.len()) {
            return Err(Error::Index("indices are out-of-bounds".to_owned()));
        }
        Ok(self.take_in_range(positions))
    }

    /// Returns the values where `mask` (as long as the Series) is true, with their labels
    /// ([`Index::masked`] keeps a `freq`). A mask that is true everywhere gives a view of
    /// the values (the stride stays), as pandas' take of every position does.
    pub(crate) fn masked(&self, mask: &[bool]) -> Self {
        let positions = crate::column::mask_positions(mask);
        Self {
            values: self.values.take_in_range(&positions),
            index: self.index.masked(mask),
            name: self.name.clone(),
            stride: self.stride_of_take(&positions),
        }
    }

    /// Returns the values at `positions`, which the caller computed from this Series,
    /// with their labels: a position past the end is left out. Every position in its
    /// order gives a view of the values (`is_range_indexer`: pandas returns
    /// `copy(deep=False)`), which keeps the stride.
    pub(crate) fn take_in_range(&self, positions: &[usize]) -> Self {
        Self {
            values: self.values.take_in_range(positions),
            index: self.index.take_in_range(positions),
            name: self.name.clone(),
            stride: self.stride_of_take(positions),
        }
    }

    /// Returns the stride of a take of `positions`: the own one if they are every position
    /// in its order, else 1 (a new array).
    fn stride_of_take(&self, positions: &[usize]) -> isize {
        let every =
            positions.len() == self.len() && positions.iter().enumerate().all(|(i, &p)| i == p);
        if every { self.stride } else { 1 }
    }

    /// Returns `Series.iloc[i]` (a negative `i` counts from the end).
    ///
    /// # Errors
    ///
    /// `IndexError("single positional indexer is out-of-bounds")`;
    /// [`Error::NotPorted`] for `datetime64` values.
    pub fn iloc(&self, i: i64) -> Result<Scalar, Error> {
        match position(i, self.len()) {
            Some(p) => self.values.get(p),
            None => Err(Error::Index(
                "single positional indexer is out-of-bounds".to_owned(),
            )),
        }
    }

    /// Returns `Series.iloc[positions]`.
    ///
    /// # Errors
    ///
    /// `IndexError("positional indexers are out-of-bounds")`.
    pub fn iloc_take(&self, positions: &[i64]) -> Result<Self, Error> {
        let mut taken = Vec::with_capacity(positions.len());
        for &i in positions {
            match position(i, self.len()) {
                Some(p) => taken.push(p),
                None => {
                    return Err(Error::Index(
                        "positional indexers are out-of-bounds".to_owned(),
                    ));
                }
            }
        }
        let mut result = self.take_in_range(&taken);
        // pandas compares the positions as given: negative ones make a new array.
        if positions.iter().any(|&i| i < 0) {
            result.stride = 1;
        }
        Ok(result)
    }

    /// Returns `Series.iloc[start:stop:step]`. A `RangeIndex` stays a `RangeIndex`
    /// (`RangeIndex._getitem_slice`).
    ///
    /// # Errors
    ///
    /// `ValueError("slice step cannot be zero")`.
    pub fn iloc_slice(
        &self,
        start: Option<i64>,
        stop: Option<i64>,
        step: Option<i64>,
    ) -> Result<Self, Error> {
        let positions = slice_positions(start, stop, step, self.len())?;
        let index = self.index.slice(start, stop, step)?;
        // A slice is a view: its step multiplies the step of the values.
        let step = step.map_or(1, |k| isize::try_from(k).unwrap_or(isize::MAX));
        Ok(Self {
            values: self.values.take_in_range(&positions),
            index,
            name: self.name.clone(),
            stride: self.stride.saturating_mul(step),
        })
    }

    /// Returns `Series.loc[label]`: the value of a label that occurs once, the Series of
    /// one that occurs more often.
    ///
    /// # Errors
    ///
    /// `KeyError(label)` for a missing label.
    pub fn loc(&self, label: &Scalar) -> Result<Located, Error> {
        let found = self.index.positions(label);
        match found.len() {
            0 => Err(Error::key(&label.repr())),
            1 => Ok(Located::Value(
                self.values
                    .get(found.first().copied().unwrap_or(usize::MAX))?,
            )),
            _ => {
                let mut taken = self.take_in_range(&found);
                // A monotonic increasing index finds the run of the label as a slice
                // (`_get_loc_duplicates`): a view of the values; else a new array.
                taken.stride = if self.index.is_monotonic_increasing() {
                    self.stride
                } else {
                    1
                };
                Ok(Located::Series(taken))
            }
        }
    }

    /// Returns `Series.loc[labels]` of a list of labels, in their order, each label as
    /// often as the index holds it.
    ///
    /// # Errors
    ///
    /// `KeyError("[5] not in index")` naming the missing labels if some are found, and
    /// `KeyError("None of [Index([5, 6], dtype='int64')] are in the [index]")` if none
    /// is, `dtype='object'` (`'str'` for strings) where the index repeats labels
    /// ([`Error::NotPorted`] where that repr is not one of ints or strings).
    pub fn loc_list(&self, labels: &[Scalar], labels_dtype: Dtype) -> Result<Self, Error> {
        let mut positions = Vec::new();
        let mut missing: Vec<Scalar> = Vec::new();
        let mut misses = 0_usize;
        for label in labels {
            let found = self.index.positions(label);
            if found.is_empty() {
                misses = misses.saturating_add(1);
                if !missing.iter().any(|m| m.table_eq(label)) {
                    missing.push(label.clone());
                }
            }
            positions.extend(found);
        }
        if !missing.is_empty() {
            // `_raise_if_missing`: the requested labels as `reindex` names them, with the
            // name of the index; every miss counts, repeated or not.
            if misses == labels.len() {
                // A unique index names them as `reindex` infers them; one whose labels
                // repeat builds an object array (`_reindex_non_unique`), of which only
                // strings infer `str`.
                let shown = if self.index.is_unique() {
                    labels_dtype.name()
                } else if labels.iter().all(|l| matches!(l, Scalar::Str(_))) {
                    "str".to_owned()
                } else {
                    "object".to_owned()
                };
                let repr = index_repr(labels, &shown, &self.index.name).ok_or_else(|| {
                    Error::NotPorted("the repr of an Index of these labels".to_owned())
                })?;
                return Err(Error::key(&str_repr(&format!(
                    "None of [{repr}] are in the [index]"
                ))));
            }
            return Err(Error::key(&str_repr(&format!(
                "{} not in index",
                labels_repr(&missing)
            ))));
        }
        // `loc` of a list reindexes: always a new array.
        let mut taken = self.take_in_range(&positions);
        taken.stride = 1;
        Ok(taken)
    }

    /// Returns `series[mask]` of a bool array.
    ///
    /// # Errors
    ///
    /// `IndexError("Boolean index has wrong length: 2 instead of 3")`.
    pub fn filter(&self, mask: &[bool]) -> Result<Self, Error> {
        crate::column::check_mask(mask, self.len())?;
        Ok(self.masked(mask))
    }

    /// Returns `series[condition]` of a bool Series with the same labels.
    ///
    /// # Errors
    ///
    /// [`Error::NotPorted`] for a condition with other labels, which pandas aligns.
    pub fn filter_series(&self, condition: &Self) -> Result<Self, Error> {
        let Column::Bool(mask) = &condition.values else {
            return Err(Error::NotPorted(
                "an indexer Series that is not bool".to_owned(),
            ));
        };
        if !condition.index.same_labels(&self.index) {
            return Err(Error::NotPorted(
                "a bool indexer with other labels".to_owned(),
            ));
        }
        self.filter(mask)
    }

    /// Returns `Series.reindex(labels, fill_value=fill, method=method)`.
    ///
    /// The new index is `labels`; given as a list it takes the name of this index
    /// (`preserve_names`). Equal labels copy the values; else the index must be unique
    /// and each label takes the value of its position, or `fill` (NaN by default, with
    /// the dtype promoted where a label is missing, [`Column::take_or_fill`]). `method`
    /// `bfill` takes the next label at or after a missing one, `ffill` the one before,
    /// over a monotonic increasing index.
    ///
    /// # Errors
    ///
    /// `ValueError("cannot reindex on an axis with duplicate labels")`,
    /// `ValueError("index must be monotonic increasing or decreasing")`.
    pub fn reindex(
        &self,
        labels: &Index,
        labels_is_list: bool,
        fill: Option<&Scalar>,
        method: Option<FillMethod>,
    ) -> Result<Self, Error> {
        let target = if labels_is_list && labels.is_empty() {
            self.index.slice(None, Some(0), None)?
        } else {
            labels.clone()
        };
        let indexer = if self.index.same_labels(&target) {
            None
        } else if self.index.is_unique() {
            Some(self.index.indexer(&target))
        } else {
            return Err(Error::Value(
                "cannot reindex on an axis with duplicate labels".to_owned(),
            ));
        };
        let target = self.wrap_reindex_result(target, labels_is_list);
        let Some(mut indexer) = indexer else {
            // Equal labels: pandas returns a view of the values.
            return Ok(Self {
                values: self.values.clone(),
                index: target,
                name: self.name.clone(),
                stride: self.stride,
            });
        };
        if let Some(method) = method
            && !target.is_empty()
        {
            let increasing = if self.index.is_monotonic_increasing() {
                true
            } else if self.index.is_monotonic_decreasing() {
                false
            } else {
                return Err(Error::Value(
                    "index must be monotonic increasing or decreasing".to_owned(),
                ));
            };
            let own = self.index.column();
            let theirs = target.column();
            refuse_mixed_fill(
                &own,
                &theirs,
                method,
                increasing && target.is_monotonic_increasing(),
            )?;
            for (j, slot) in indexer.iter_mut().enumerate() {
                if slot.is_some() {
                    continue;
                }
                *slot = fill_position(&own, &theirs, j, method, increasing);
            }
        }
        if let (Column::Str(_), Some(value)) = (&self.values, fill)
            && !value.is_na()
            && !matches!(value, Scalar::Str(_))
        {
            // `StringArray._validate_scalar` of the fill of `take`.
            return Err(Error::Type(format!(
                "Invalid value '{}' for dtype 'str'. Value should be a string or missing \
                 value, got '{}' instead.",
                value.repr(),
                value.type_name()
            )));
        }
        Ok(Self {
            values: self.values.take_or_fill(&indexer, fill),
            index: target,
            name: self.name.clone(),
            stride: 1,
        })
    }

    /// Returns the labels of a reindex as `Index._wrap_reindex_result` gives them: a
    /// `RangeIndex` turns int64 labels that are not a `RangeIndex` into one where they
    /// are a range ([`Index::range_shallow_copy`], with their name); labels from a list
    /// take the name of the index.
    fn wrap_reindex_result(&self, target: Index, labels_is_list: bool) -> Index {
        let mut target = match (&self.index.labels, &target.labels) {
            (Labels::Range { .. }, Labels::Values(Column::Int64(values))) => self
                .index
                .range_shallow_copy(values.clone(), target.name.clone()),
            _ => target,
        };
        if labels_is_list {
            target.name = self.index.name.clone();
        }
        target
    }

    /// Returns the aligned operands of a binary operator between Series
    /// (`Series._align_for_op`): equal indexes stay, else both are reindexed to the
    /// outer join of the indexes ([`crate::setops::join_outer`]).
    fn align(&self, other: &Self) -> Result<(Self, Self), Error> {
        if self.index.same_labels(&other.index) {
            return Ok((self.clone(), other.clone()));
        }
        let joined = crate::setops::join_outer(&self.index, &other.index)?;
        Ok((
            self.reindex_indexer(&joined),
            other.reindex_indexer(&joined),
        ))
    }

    /// Returns the values of `aligned` at the labels of `self` as `self.align(aligned,
    /// join="left")` gives them (no join for equal labels, NaN or a promotion for a label
    /// `aligned` lacks), and whether the join repeats a label of `self` (one that
    /// `aligned` holds more than once).
    ///
    /// # Errors
    ///
    /// [`Error::NotPorted`] for labels of two dtypes where one side repeats a label
    /// (pandas joins them in a common dtype).
    fn left_aligned(&self, aligned: &Self) -> Result<(Column, bool), Error> {
        if aligned.index.same_labels(&self.index) {
            return Ok((aligned.values.clone(), false));
        }
        let unique = self.index.is_unique() && aligned.index.is_unique();
        if unique {
            let rows = aligned.index.indexer(&self.index);
            return Ok((aligned.values.take_or_fill(&rows, None), false));
        }
        if self.index.column().dtype() != aligned.index.column().dtype() {
            return Err(Error::NotPorted(
                "aligning repeated labels of two dtypes".to_owned(),
            ));
        }
        let rows = self.index.left_join_rows(&aligned.index);
        let repeated = rows.len() != self.len();
        Ok((aligned.values.take_or_fill(&rows, None), repeated))
    }

    /// Returns the values at the labels of `join` with that index as it is, NaN (or a
    /// promotion) where a label is missing (`NDFrame._reindex_indexer` of `align`; unlike
    /// [`Series::reindex`] a `RangeIndex` does not wrap the result). The labels of `self`
    /// are unique or equal to `join` ([`crate::setops::join_outer`] refuses others).
    fn reindex_indexer(&self, join: &Index) -> Self {
        let values = if self.index.same_labels(join) {
            self.values.clone()
        } else {
            self.values.take_or_fill(&self.index.indexer(join), None)
        };
        Self {
            values,
            index: join.clone(),
            name: self.name.clone(),
            stride: 1,
        }
    }

    /// Returns `self <op> other` (`Series.__add__`, `__lt__`, `__and__`, ...).
    ///
    /// Arithmetic aligns the labels first; comparisons and logical operators need the
    /// same labels. The name is the name both operands share, else `None`. Element
    /// types follow numpy: int64 with int64 stays int64 (and wraps) except for `/`, a
    /// float operand makes float64, comparisons make bool.
    ///
    /// # Errors
    ///
    /// `ValueError("Can only compare identically-labeled Series objects")`;
    /// [`Error::NotPorted`] for other dtypes and for alignments the port does not hold.
    pub fn binary(&self, op: BinaryOp, other: &Operand) -> Result<Self, Error> {
        match other {
            Operand::Scalar(s) => {
                let right = scalar_column(s, self.len())?;
                let values = elementwise(op, &self.values, &right)?;
                Ok(self.with_values(values))
            }
            Operand::Series(o) => {
                let name = if self.name.table_eq(&o.name) {
                    self.name.clone()
                } else {
                    Scalar::None
                };
                if op.is_comparison() || op.is_logical() {
                    if !self.index.same_labels(&o.index) {
                        if op.is_comparison() {
                            return Err(Error::Value(
                                "Can only compare identically-labeled Series objects".to_owned(),
                            ));
                        }
                        return Err(Error::NotPorted(
                            "a logical operator over other labels".to_owned(),
                        ));
                    }
                    let values = elementwise(op, &self.values, &o.values)?;
                    return Ok(Self {
                        values,
                        index: self.index.clone(),
                        name,
                        stride: 1,
                    });
                }
                let (left, right) = self.align(o)?;
                let values = elementwise(op, &left.values, &right.values)?;
                Ok(Self {
                    values,
                    index: left.index,
                    name,
                    stride: 1,
                })
            }
        }
    }

    /// Returns `Series.where(condition, other)`: the value where the condition is true,
    /// `other` (NaN by default) where it is false (`Block.where`).
    ///
    /// A condition that is true everywhere keeps the dtype. Else `other` must fit the
    /// dtype (`np_can_hold_element`): a float that is a whole number fits int64; if it
    /// does not, the values are promoted first (int64 with NaN or a fraction to
    /// float64, bool with anything but a bool to object). A `str` Series checks only the
    /// values it writes. A Series `other` is aligned on the labels of `self`
    /// (`align(join="left")`); a condition Series is [`Series::where_series`].
    ///
    /// # Errors
    ///
    /// `ValueError` for a condition or values of another length;
    /// `InvalidIndexError("Cannot align with an object that has duplicate labels")` where
    /// a label of `self` is in `other` more than once; [`Error::NotPorted`] for other
    /// dtypes.
    pub fn where_(&self, condition: &[bool], other: &WhereOther) -> Result<Self, Error> {
        if condition.len() != self.len() {
            return Err(Error::Value(
                "Array conditional must be same shape as self".to_owned(),
            ));
        }
        let aligned;
        let other = match other {
            WhereOther::Series(o) => {
                let (values, repeated) = self.left_aligned(o)?;
                if repeated {
                    return Err(Error::InvalidIndex(
                        "Cannot align with an object that has duplicate labels".to_owned(),
                    ));
                }
                aligned = WhereOther::Values(values);
                &aligned
            }
            WhereOther::Values(v) if v.len() == 1 && self.len() != 1 => {
                aligned = WhereOther::Values(v.take_in_range(&vec![0; self.len()]));
                &aligned
            }
            WhereOther::Values(v) if v.len() != self.len() => {
                return Err(Error::Value(format!(
                    "Length of values ({}) does not match length of index ({})",
                    v.len(),
                    self.len()
                )));
            }
            other => other,
        };
        if condition.iter().all(|&c| c) {
            return Ok(self.clone());
        }
        let values = match other {
            WhereOther::Scalar(s) => {
                let target = can_hold(self.values.dtype(), s)?;
                let promoted = cast_values(&self.values, target)?;
                let filler = scalar_column(s, self.len())?;
                let filler = cast_values(&filler, target)?;
                select(condition, &promoted, &filler)?
            }
            WhereOther::Values(values) | WhereOther::Series(Series { values, .. })
                if self.values.dtype() == Dtype::Str && fits_str(values, condition) =>
            {
                // A `str` array checks only the values it writes (`ExtensionArray._putmask`).
                let filler = Column::Str(
                    values
                        .to_objects()
                        .into_iter()
                        .map(|x| match x {
                            Scalar::Str(text) => Some(text),
                            _ => None,
                        })
                        .collect(),
                );
                select(condition, &self.values, &filler)?
            }
            WhereOther::Values(values) | WhereOther::Series(Series { values, .. }) => {
                let target = common_dtype(self.values.dtype(), values);
                let promoted = cast_values(&self.values, target)?;
                let filler = cast_values(values, target)?;
                select(condition, &promoted, &filler)?
            }
        };
        Ok(self.with_values(values))
    }

    /// Returns `Series.where(condition, other)` of a Series condition: aligned on the
    /// labels of `self` (`align(join="right")`), a label it lacks counts as false.
    ///
    /// # Errors
    ///
    /// `ValueError("cannot reindex on an axis with duplicate labels")` where a label of
    /// `self` is in the condition more than once (the join repeats it and pandas
    /// reindexes the result); [`Error::NotPorted`] for a condition that is not bool; see
    /// [`Series::where_`].
    pub fn where_series(&self, condition: &Self, other: &WhereOther) -> Result<Self, Error> {
        let (values, repeated) = self.left_aligned(condition)?;
        if repeated {
            return Err(Error::Value(
                "cannot reindex on an axis with duplicate labels".to_owned(),
            ));
        }
        let mask: Vec<bool> = match &values {
            Column::Bool(v) => v.clone(),
            // A missing label after the reindex: object of bools and NaN, filled false.
            Column::Object(v) if v.iter().all(|x| x.is_bool() || x.is_na()) => v
                .iter()
                .map(|x| matches!(x, Scalar::Bool(true) | Scalar::NpBool(true)))
                .collect(),
            other => {
                return Err(Error::NotPorted(format!(
                    "a where condition of {}",
                    other.dtype().name()
                )));
            }
        };
        self.where_(&mask, other)
    }

    /// Returns `Series.clip(lower, upper)` of number bounds (`NDFrame.clip`,
    /// `_clip_with_scalar`).
    ///
    /// A NaN bound counts as none. With both bounds they are put in order (Python's
    /// `min` and `max`, so equal ones keep their places). Each bound is a
    /// [`Series::where_`] with the condition `isna | self >= lower` (then `isna | self <=
    /// upper`, again of the **original** values): `-0.0` stays above a bound `0.0`.
    ///
    /// # Errors
    ///
    /// [`Error::NotPorted`] for other dtypes.
    pub fn clip(&self, lower: Option<&Scalar>, upper: Option<&Scalar>) -> Result<Self, Error> {
        let mut lower = lower.filter(|l| !l.is_na()).cloned();
        let mut upper = upper.filter(|u| !u.is_na()).cloned();
        if let (Some(l), Some(u)) = (&lower, &upper) {
            let (lo, hi) = (l.as_number(), u.as_number());
            if let (Some(lo), Some(hi)) = (lo, hi) {
                let new_lower = if hi < lo { u.clone() } else { l.clone() };
                let new_upper = if hi > lo { u.clone() } else { l.clone() };
                lower = Some(new_lower);
                upper = Some(new_upper);
            }
        }
        let mask = self.values.na_mask();
        let mut result = self.clone();
        if let Some(l) = &lower {
            let ge = compare_scalar(&self.values, l, |a, b| a >= b)?;
            let cond: Vec<bool> = mask.iter().zip(&ge).map(|(&m, &g)| m || g).collect();
            result = result.where_(&cond, &WhereOther::Scalar(l.clone()))?;
        }
        if let Some(u) = &upper {
            let le = compare_scalar(&self.values, u, |a, b| a <= b)?;
            let cond: Vec<bool> = mask.iter().zip(&le).map(|(&m, &g)| m || g).collect();
            result = result.where_(&cond, &WhereOther::Scalar(u.clone()))?;
        }
        Ok(result)
    }

    /// Returns `Series.abs()`.
    ///
    /// # Errors
    ///
    /// [`Error::NotPorted`] for other dtypes than float64 and int64.
    pub fn abs(&self) -> Result<Self, Error> {
        let values = match &self.values {
            Column::Float64(v) => Column::Float64(v.iter().map(|x| x.abs()).collect()),
            Column::Int64(v) => Column::Int64(v.iter().map(|x| x.wrapping_abs()).collect()),
            // `np.abs` of bool is the identity.
            Column::Bool(v) => Column::Bool(v.clone()),
            other => return Err(Error::NotPorted(format!("abs of {}", other.dtype().name()))),
        };
        Ok(self.with_values(values))
    }

    /// Returns `Series.diff(periods)`: `x[i] - x[i - periods]` (`algorithms.diff`), NaN
    /// where `i - periods` is outside. int64 is subtracted in int64 (it wraps) and the
    /// result is float64.
    ///
    /// # Errors
    ///
    /// [`Error::NotPorted`] for other dtypes than float64 and int64.
    pub fn diff(&self, periods: i64) -> Result<Self, Error> {
        let n = self.len();
        let lag = |i: usize| -> Option<usize> {
            let j = i64::try_from(i).ok()?.checked_sub(periods)?;
            usize::try_from(j).ok().filter(|&j| j < n)
        };
        #[allow(clippy::cast_precision_loss)]
        let values: Vec<f64> = match &self.values {
            Column::Float64(v) => v
                .iter()
                .enumerate()
                .map(|(i, x)| lag(i).and_then(|j| v.get(j)).map_or(f64::NAN, |y| x - y))
                .collect(),
            Column::Int64(v) => v
                .iter()
                .enumerate()
                .map(|(i, x)| {
                    lag(i)
                        .and_then(|j| v.get(j))
                        .map_or(f64::NAN, |y| x.wrapping_sub(*y) as f64)
                })
                .collect(),
            other => {
                return Err(Error::NotPorted(format!(
                    "diff of {}",
                    other.dtype().name()
                )));
            }
        };
        Ok(self.with_values(Column::Float64(values)))
    }

    /// Returns `Series.shift(periods)`: the values moved by `periods` positions, NaN in
    /// the places they leave (`None` for object; int64 becomes float64 and bool object,
    /// also without values; with `periods = 0` the dtype stays).
    #[must_use]
    pub fn shift(&self, periods: i64) -> Self {
        let n = self.len();
        if periods == 0 {
            return self.clone();
        }
        let positions: Vec<Option<usize>> = (0..n)
            .map(|i| {
                let j = i64::try_from(i).ok()?.checked_sub(periods)?;
                usize::try_from(j).ok().filter(|&j| j < n)
            })
            .collect();
        // `Block.shift`: object fills `None`, the others NaN; the dtype is promoted for
        // the fill even without values (`maybe_upcast`).
        let fill = matches!(self.values, Column::Object(_)).then_some(&Scalar::None);
        let values = if n == 0 {
            self.values.take_or_fill(&[None], fill).take_in_range(&[])
        } else {
            self.values.take_or_fill(&positions, fill)
        };
        self.with_values(values)
    }

    /// Returns `pd.to_numeric(series, errors="coerce")`.
    ///
    /// float64, int64 and bool stay as they are; datetime64 and timedelta64 give their
    /// int64 counts (NaT `-2**63`). Of object and `str` values (`maybe_convert_numeric`)
    /// `None` and NaN are missing, a bool, int or float is a number, and a string is
    /// parsed as pandas' `floatify` does ([`numeric_text`]); a string that is not a
    /// number is NaN. The result is float64 if a value is missing, a float, not a number,
    /// or an int past `[-2**63, 2**64)`; else int64 if an int or an int string is seen;
    /// else bool if a bool is; else (no values) int64.
    ///
    /// # Errors
    ///
    /// [`Error::NotPorted`] where pandas gives uint64 (an int string past `2**63 - 1`
    /// with no negative or missing value).
    pub fn to_numeric(&self) -> Result<Self, Error> {
        let values = match &self.values {
            Column::Float64(_) | Column::Int64(_) | Column::Bool(_) => return Ok(self.clone()),
            Column::Datetime64(_, counts) | Column::Timedelta64(_, counts) => {
                Column::Int64(counts.clone())
            }
            Column::Object(items) => numeric_values(items.iter().map(|item| match item {
                Scalar::None => Item::Missing,
                Scalar::Bool(b) | Scalar::NpBool(b) => Item::Bool(*b),
                Scalar::Int(i) | Scalar::NpInt64(i) => Item::Int(*i),
                Scalar::Float(x) | Scalar::NpFloat64(x) => Item::Float(*x),
                Scalar::Str(text) => Item::Text(text),
            }))?,
            Column::Str(items) => numeric_values(
                items
                    .iter()
                    .map(|item| item.as_deref().map_or(Item::Missing, Item::Text)),
            )?,
        };
        Ok(self.with_values(values))
    }

    /// Returns `Series.astype(dtype)` for the conversions the reference makes: to
    /// float64, int64, bool, object.
    ///
    /// # Errors
    ///
    /// `IntCastingNaNError("Cannot convert non-finite values (NA or inf) to integer. ...")`,
    /// `ValueError("could not convert string to float: 'a'")`; [`Error::NotPorted`] for
    /// other conversions.
    pub fn astype(&self, dtype: Dtype) -> Result<Self, Error> {
        if self.values.dtype() == dtype {
            // `copy=False`: a view of the values.
            return Ok(self.clone());
        }
        Ok(self.with_values(cast_values_strict(&self.values, dtype)?))
    }

    /// Returns `Series.isin(values)`: whether each value equals one of `values`, as
    /// pandas' hash tables compare (numbers across types, NaN equal to NaN).
    #[must_use]
    pub fn isin(&self, values: &[Scalar]) -> Self {
        let mask: Vec<bool> = (0..self.len())
            .map(|i| values.iter().any(|v| element_matches(&self.values, i, v)))
            .collect();
        self.with_values(Column::Bool(mask))
    }

    /// Returns `Series.duplicated(keep)`, see [`duplicated`].
    #[must_use]
    pub fn duplicated(&self, keep: Keep) -> Self {
        self.with_values(Column::Bool(duplicated(&self.values, keep)))
    }

    /// Returns `Series.drop_duplicates(keep)`: the values that are not [`duplicated`].
    #[must_use]
    pub fn drop_duplicates(&self, keep: Keep) -> Self {
        let mask: Vec<bool> = duplicated(&self.values, keep).iter().map(|d| !d).collect();
        self.take_in_range(&crate::column::mask_positions(&mask))
    }

    /// Returns `Series.nunique(dropna)`: the number of distinct values (a Python int).
    #[must_use]
    pub fn nunique(&self, dropna: bool) -> Scalar {
        let first = duplicated(&self.values, Keep::First);
        let count = first
            .iter()
            .enumerate()
            .filter(|&(i, &seen)| !seen && !(dropna && self.values.is_na(i)))
            .count();
        Scalar::Int(i64::try_from(count).unwrap_or(i64::MAX))
    }

    /// Returns `Series.sort_index(ascending)`.
    ///
    /// A monotonic index (in the order asked for) is kept as it is. Otherwise pandas
    /// sorts the labels with [`nargsort`]: equal labels end in the order numpy's
    /// `argsort(kind="quicksort")` leaves them, missing labels last.
    ///
    /// # Errors
    ///
    /// [`Error::NotPorted`] for labels that do not compare.
    pub fn sort_index(&self, ascending: bool) -> Result<Self, Error> {
        let sorted = if ascending {
            self.index.is_monotonic_increasing()
        } else {
            self.index.is_monotonic_decreasing()
        };
        if sorted {
            return Ok(self.clone());
        }
        let order = nargsort(&self.index.column(), ascending)?;
        Ok(self.take_in_range(&order))
    }

    /// Returns `Series.sort_values(ascending)`: [`nargsort`] of the values, without the
    /// shortcut of `sort_index` for values in order, so numpy's sort decides the order of
    /// equal values even there. Missing values last.
    ///
    /// An order that keeps every position returns the Series as it is, with the same
    /// index ([`Index::is_`], a `RangeIndex` with its own stop); another order takes the
    /// values and `index[indexer]`, which clears the `freq` of a `DatetimeIndex` (where
    /// [`Series::take`] keeps or infers it).
    ///
    /// # Errors
    ///
    /// [`Error::NotPorted`] for values that do not compare.
    pub fn sort_values(&self, ascending: bool) -> Result<Self, Error> {
        let order = nargsort(&self.values, ascending)?;
        if order.iter().enumerate().all(|(i, &p)| i == p) {
            return Ok(self.clone());
        }
        let mut sorted = self.take_in_range(&order);
        sorted.index.freq = None;
        Ok(sorted)
    }

    /// Returns `Series.sum(skipna, min_count)`, see [`nanops::sum`].
    ///
    /// # Errors
    ///
    /// See [`nanops::sum`].
    pub fn sum(&self, skipna: bool, min_count: usize) -> Result<Scalar, Error> {
        nanops::sum(&self.values, skipna, min_count)
    }

    /// Returns `Series.mean(skipna)`, see [`nanops::mean`].
    ///
    /// # Errors
    ///
    /// See [`nanops::mean`].
    pub fn mean(&self, skipna: bool) -> Result<Scalar, Error> {
        nanops::mean(&self.values, skipna)
    }

    /// Returns `Series.max(skipna)`, see [`nanops::extreme`].
    ///
    /// # Errors
    ///
    /// See [`nanops::extreme`].
    pub fn max(&self, skipna: bool) -> Result<Scalar, Error> {
        nanops::extreme(&self.values, Extreme::Max, skipna, self.stride)
    }

    /// Returns `Series.min(skipna)`, see [`nanops::extreme`].
    ///
    /// # Errors
    ///
    /// See [`nanops::extreme`].
    pub fn min(&self, skipna: bool) -> Result<Scalar, Error> {
        nanops::extreme(&self.values, Extreme::Min, skipna, self.stride)
    }

    /// Returns `Series.to_numpy(dtype=float)`: the numbers as floats; object and `str`
    /// values cast one by one as numpy casts an object array, the same cast as
    /// [`Series::astype`] to float64 (Python's `float()`, `None` and a missing `str` as
    /// NaN).
    ///
    /// # Errors
    ///
    /// `ValueError("could not convert string to float: 'a'")` of an object or `str`
    /// value; [`Error::NotPorted`] for `datetime64` and `timedelta64`.
    pub fn to_f64(&self) -> Result<Vec<f64>, Error> {
        if let Some(values) = self.values.to_f64() {
            return Ok(values);
        }
        match &self.values {
            Column::Object(_) | Column::Str(_) => {
                match cast_values_strict(&self.values, Dtype::Float64)? {
                    Column::Float64(values) => Ok(values),
                    other => Err(Error::NotPorted(format!(
                        "to_numpy(float) gave {}",
                        other.dtype().name()
                    ))),
                }
            }
            _ => Err(Error::NotPorted(format!(
                "to_numpy(float) of {}",
                self.values.dtype().name()
            ))),
        }
    }

    /// Returns `Series.to_dict()`: label and value pairs in the order of the index; a
    /// label that occurs again replaces the value of the first one in its place.
    ///
    /// # Errors
    ///
    /// [`Error::NotPorted`] for `datetime64` labels or values.
    pub fn to_dict(&self) -> Result<Vec<(Scalar, Scalar)>, Error> {
        let values = self.values.to_objects();
        let mut pairs: Vec<(Scalar, Scalar)> = Vec::new();
        for (i, value) in values.into_iter().enumerate() {
            // Iterating an Index yields Python scalars (`Index.__iter__` is `tolist`).
            let label = self.index.label(i)?.native();
            // Each NaN label is a new float object, a key of its own.
            let nan = label.as_float().is_some_and(f64::is_nan);
            if let Some(slot) = pairs.iter_mut().find(|(l, _)| !nan && l.table_eq(&label)) {
                slot.1 = value;
            } else {
                pairs.push((label, value));
            }
        }
        Ok(pairs)
    }
}

/// Which of equal values `duplicated` leaves unmarked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// `keep="first"`.
    First,
    /// `keep="last"`.
    Last,
    /// `keep=False`: every value that occurs more than once is marked.
    None,
}

/// Returns `duplicated(values, keep)` (`pandas/_libs/hashtable_func_helper.pxi`): equal
/// as the hash tables compare (`0.0` equals `-0.0`, NaN equals NaN, `None` equals `None`
/// but not NaN in `object`).
#[must_use]
pub fn duplicated(values: &Column, keep: Keep) -> Vec<bool> {
    let n = values.len();
    let same = |i: usize, j: usize| same_label(values, i, values, j);
    (0..n)
        .map(|i| match keep {
            Keep::First => (0..i).any(|j| same(i, j)),
            Keep::Last => (i.saturating_add(1)..n).any(|j| same(i, j)),
            Keep::None => (0..n).any(|j| j != i && same(i, j)),
        })
        .collect()
}

/// Returns whether the value at `i` matches a value of `isin`.
///
/// A bool counts as the number 0 or 1 against numbers (`1` is in `[True]`, `True` in
/// `[1]`), as `algorithms.isin` compares them after finding the common dtype.
fn element_matches(values: &Column, i: usize, value: &Scalar) -> bool {
    match (values, value) {
        (Column::Float64(v), _) if v.get(i).is_some_and(|x| x.is_nan()) => {
            value.as_float().is_some_and(f64::is_nan)
        }
        (Column::Int64(_) | Column::Float64(_), Scalar::Bool(b) | Scalar::NpBool(b)) => {
            values.label_eq(i, &Scalar::Int(i64::from(*b)))
        }
        (
            Column::Bool(v),
            Scalar::Int(_) | Scalar::NpInt64(_) | Scalar::Float(_) | Scalar::NpFloat64(_),
        ) => v
            .get(i)
            .is_some_and(|&b| Column::Int64(vec![i64::from(b)]).label_eq(0, value)),
        _ => values.label_eq(i, value),
    }
}

/// Returns the order that sorts unique labels, missing ones last.
pub(crate) fn argsort(values: &Column, ascending: bool) -> Result<Vec<usize>, Error> {
    let n = values.len();
    let (mut present, missing): (Vec<usize>, Vec<usize>) = (0..n).partition(|&i| !values.is_na(i));
    let mut failed = false;
    present.sort_by(|&a, &b| {
        compare(values, a, b).unwrap_or_else(|| {
            failed = true;
            std::cmp::Ordering::Equal
        })
    });
    if failed {
        return Err(Error::NotPorted(
            "sorting values that do not compare".to_owned(),
        ));
    }
    if !ascending {
        present.reverse();
    }
    present.extend(missing);
    Ok(present)
}

/// Returns pandas' `nargsort(values, kind="quicksort", ascending, na_position="last")`:
/// the positions of the values that are present sorted with numpy's `argsort`
/// ([`npsort`]), for a descending order reversed before and after the sort, then the
/// positions of the missing values in their order.
///
/// numpy's sort depends on the dtype: int64 and float64 take x86-simd-sort (AVX2),
/// datetime64, timedelta64 and bool numpy's introsort, `str` and object the generic
/// introsort with Python's `<`. None of them is stable.
///
/// # Errors
///
/// [`Error::NotPorted`] for values that do not compare, or where numpy's vector sort
/// would return its padding position ([`npsort::ArgsortError`]).
pub(crate) fn nargsort(values: &Column, ascending: bool) -> Result<Vec<usize>, Error> {
    let (mut present, missing): (Vec<usize>, Vec<usize>) =
        (0..values.len()).partition(|&i| !values.is_na(i));
    if !ascending {
        present.reverse();
    }
    fn gather<T: Copy>(v: &[T], positions: &[usize]) -> Vec<T> {
        positions
            .iter()
            .filter_map(|&i| v.get(i).copied())
            .collect()
    }
    let simd = |result: Result<Vec<usize>, npsort::ArgsortError>| {
        result.map_err(|e| Error::NotPorted(e.to_string()))
    };
    let order = match values {
        Column::Int64(v) => simd(npsort::argsort_i64(&gather(v, &present)))?,
        Column::Float64(v) => simd(npsort::argsort_f64(&gather(v, &present)))?,
        Column::Datetime64(_, v) | Column::Timedelta64(_, v) => {
            let keys = gather(v, &present);
            npsort::argsort_by(keys.len(), false, |a, b| keys.get(a) < keys.get(b))
        }
        Column::Bool(v) => {
            let keys = gather(v, &present);
            npsort::argsort_by(keys.len(), false, |a, b| keys.get(a) < keys.get(b))
        }
        Column::Str(_) | Column::Object(_) => {
            let mut failed = false;
            let order = npsort::argsort_by(present.len(), true, |a, b| {
                match (present.get(a), present.get(b)) {
                    (Some(&i), Some(&j)) => match compare(values, i, j) {
                        Some(ordering) => ordering == std::cmp::Ordering::Less,
                        None => {
                            failed = true;
                            false
                        }
                    },
                    _ => false,
                }
            });
            if failed {
                return Err(Error::NotPorted(
                    "sorting values that do not compare".to_owned(),
                ));
            }
            order
        }
    };
    let mut indexer: Vec<usize> = order
        .iter()
        .filter_map(|&o| present.get(o).copied())
        .collect();
    if !ascending {
        indexer.reverse();
    }
    indexer.extend(missing);
    Ok(indexer)
}

/// A fill method of `reindex`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FillMethod {
    /// `method="ffill"` (`"pad"`).
    Forward,
    /// `method="bfill"` (`"backfill"`).
    Backward,
}

/// Returns the kind of labels a fill method compares, the Python type of its elements:
/// `Some("int")`, `Some("float")`, `Some("str")`, `None` for other labels.
fn element_type(labels: &Column) -> Option<&'static str> {
    match labels {
        Column::Int64(_) => Some("int"),
        Column::Float64(_) => Some("float"),
        Column::Str(_) => Some("str"),
        _ => None,
    }
}

/// Refuses a fill method between numbers and strings with the `TypeError` of the
/// comparison pandas makes: of the target with the index where both increase
/// (`libalgos.backfill` compares with `>`, `pad` with `<`), else of the index with the
/// target in `searchsorted` (`<`).
///
/// # Errors
///
/// `TypeError("'>' not supported between instances of 'str' and 'int'")`;
/// [`Error::NotPorted`] for labels that are neither int64, float64 nor str.
fn refuse_mixed_fill(
    own: &Column,
    theirs: &Column,
    method: FillMethod,
    both_increasing: bool,
) -> Result<(), Error> {
    if theirs.is_empty() || own.is_empty() {
        return Ok(());
    }
    let (Some(o), Some(t)) = (element_type(own), element_type(theirs)) else {
        if own.dtype() == theirs.dtype() {
            return Ok(());
        }
        return Err(Error::NotPorted(format!(
            "a fill method between {} and {} labels",
            own.dtype().name(),
            theirs.dtype().name()
        )));
    };
    if (o == "str") == (t == "str") {
        return Ok(());
    }
    let (op, first, second) = match (both_increasing, method) {
        (true, FillMethod::Backward) => ('>', t, o),
        (true, FillMethod::Forward) => ('<', t, o),
        (false, _) => ('<', o, t),
    };
    Err(Error::Type(format!(
        "'{op}' not supported between instances of '{first}' and '{second}'"
    )))
}

/// Returns the position that a fill method takes for the missing label `theirs[j]`
/// (`Index._get_fill_indexer`). Over increasing labels `ffill` takes the last smaller
/// label and `bfill` the first greater one; over decreasing labels
/// (`_searchsorted_monotonic` of the reversed labels) `ffill` takes the last greater label
/// and `bfill` the first smaller one, so both follow the order of the index.
fn fill_position(
    own: &Column,
    theirs: &Column,
    j: usize,
    method: FillMethod,
    increasing: bool,
) -> Option<usize> {
    let joined = concat_columns(own, theirs).ok()?;
    let n = own.len();
    let t = n.saturating_add(j);
    let less = |i: usize| compare(&joined, i, t) == Some(std::cmp::Ordering::Less);
    let greater = |i: usize| compare(&joined, i, t) == Some(std::cmp::Ordering::Greater);
    match (method, increasing) {
        (FillMethod::Forward, true) => (0..n).rev().find(|&i| less(i)),
        (FillMethod::Backward, true) => (0..n).find(|&i| greater(i)),
        (FillMethod::Forward, false) => (0..n).rev().find(|&i| greater(i)),
        (FillMethod::Backward, false) => (0..n).find(|&i| less(i)),
    }
}

/// Returns two columns of one dtype one after the other.
///
/// # Errors
///
/// [`Error::NotPorted`] for different dtypes.
pub fn concat_columns(a: &Column, b: &Column) -> Result<Column, Error> {
    Ok(match (a, b) {
        (Column::Float64(x), Column::Float64(y)) => Column::Float64([x.as_slice(), y].concat()),
        (Column::Int64(x), Column::Int64(y)) => Column::Int64([x.as_slice(), y].concat()),
        (Column::Bool(x), Column::Bool(y)) => Column::Bool([x.as_slice(), y].concat()),
        (Column::Object(x), Column::Object(y)) => Column::Object([x.as_slice(), y].concat()),
        (Column::Str(x), Column::Str(y)) => Column::Str([x.as_slice(), y].concat()),
        (Column::Datetime64(u, x), Column::Datetime64(w, y)) if u == w => {
            Column::Datetime64(*u, [x.as_slice(), y].concat())
        }
        _ => {
            return Err(Error::NotPorted(format!(
                "joining {} with {}",
                a.dtype().name(),
                b.dtype().name()
            )));
        }
    })
}

/// The other value of [`Series::where_`].
#[derive(Clone, Debug, PartialEq)]
pub enum WhereOther {
    /// A number or string for every place.
    Scalar(Scalar),
    /// An array: one value per place, or one value for every place.
    Values(Column),
    /// A Series: aligned on the labels of `self` (`align(join="left")`), NaN where it
    /// lacks a label.
    Series(Series),
}

/// Returns a column of one value repeated: the scalar as numpy would broadcast it.
fn scalar_column(s: &Scalar, n: usize) -> Result<Column, Error> {
    Ok(match s {
        Scalar::Float(x) | Scalar::NpFloat64(x) => Column::Float64(vec![*x; n]),
        Scalar::Int(i) | Scalar::NpInt64(i) => Column::Int64(vec![*i; n]),
        Scalar::Bool(b) | Scalar::NpBool(b) => Column::Bool(vec![*b; n]),
        Scalar::Str(t) => Column::Str(vec![Some(t.clone()); n]),
        Scalar::None => Column::Object(vec![Scalar::None; n]),
    })
}

/// Returns the dtype in which a `where` writes `other` (`np_can_hold_element`, else
/// `find_result_type`).
///
/// # Errors
///
/// [`Error::NotPorted`] for a whole float past int64 into int64: pandas fails inside
/// (`AssertionError` for `2**63`, `ValueError("Invalid integer data type 'O'.")` for
/// `1e300`).
fn can_hold(dtype: Dtype, other: &Scalar) -> Result<Dtype, Error> {
    Ok(match dtype {
        Dtype::Int64 => match other {
            Scalar::Int(_) | Scalar::NpInt64(_) => Dtype::Int64,
            Scalar::Float(x) | Scalar::NpFloat64(x) => {
                if !x.is_finite() || x.fract() != 0.0 {
                    Dtype::Float64
                } else if (-9.223_372_036_854_776e18..9.223_372_036_854_776e18).contains(x) {
                    Dtype::Int64
                } else {
                    return Err(Error::NotPorted(
                        "where of int64 with a whole float past int64 (pandas fails inside)"
                            .to_owned(),
                    ));
                }
            }
            _ => Dtype::Object,
        },
        _ => promote(dtype, other),
    })
}

/// Returns whether the values `where` writes into a `str` array (those where the
/// condition is false) fit it (`StringArray._validate_setitem_value`, `is_string_array`
/// with `skipna`): a `str` array does, an object array of strings and missing values
/// does, an array of another dtype does not, not even of NaN only.
fn fits_str(values: &Column, condition: &[bool]) -> bool {
    match values {
        Column::Str(_) => true,
        Column::Object(objects) => condition
            .iter()
            .zip(objects)
            .filter(|(keep, _)| !**keep)
            .all(|(_, x)| matches!(x, Scalar::Str(_)) || x.is_na()),
        _ => false,
    }
}

/// Returns the dtype of `where` with values (`np_can_hold_element` of the array): int64
/// keeps its dtype for float64 values that cast to int64 and back unchanged (`-2**63`
/// does, `2**63`, NaN and fractions do not); else the common dtype.
fn common_dtype(a: Dtype, values: &Column) -> Dtype {
    match (a, values) {
        (Dtype::Int64, Column::Float64(v))
            if v.iter().all(|&x| {
                #[allow(clippy::cast_precision_loss)]
                let back = float_to_int(x) as f64;
                back == x
            }) =>
        {
            Dtype::Int64
        }
        (x, values) if x == values.dtype() => x,
        (Dtype::Int64 | Dtype::Float64, Column::Int64(_) | Column::Float64(_)) => Dtype::Float64,
        _ => Dtype::Object,
    }
}

/// Converts values for a promotion: exact conversions only.
fn cast_values(values: &Column, target: Dtype) -> Result<Column, Error> {
    if values.dtype() == target {
        return Ok(values.clone());
    }
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    Ok(match (values, target) {
        (Column::Int64(v), Dtype::Float64) => {
            Column::Float64(v.iter().map(|&x| x as f64).collect())
        }
        (Column::Float64(v), Dtype::Int64) => Column::Int64(v.iter().map(|&x| x as i64).collect()),
        (Column::Bool(v), Dtype::Float64) => {
            Column::Float64(v.iter().map(|&b| f64::from(u8::from(b))).collect())
        }
        (_, Dtype::Object) => Column::Object(values.to_objects()),
        _ => {
            return Err(Error::NotPorted(format!(
                "converting {} to {}",
                values.dtype().name(),
                target.name()
            )));
        }
    })
}

/// Returns `astype` of the values.
fn cast_values_strict(values: &Column, target: Dtype) -> Result<Column, Error> {
    if values.dtype() == target {
        return Ok(values.clone());
    }
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    Ok(match (values, target) {
        (Column::Float64(v), Dtype::Int64) => {
            if v.iter().any(|x| !x.is_finite()) {
                return Err(Error::IntCastingNaN(
                    "Cannot convert non-finite values (NA or inf) to integer. Replace or remove \
                     non-finite values or cast to an integer type that supports these values \
                     (e.g. 'Int64')"
                        .to_owned(),
                ));
            }
            Column::Int64(v.iter().map(|&x| float_to_int(x)).collect())
        }
        (Column::Float64(v), Dtype::Bool) => Column::Bool(v.iter().map(|&x| x != 0.0).collect()),
        (Column::Int64(v), Dtype::Bool) => Column::Bool(v.iter().map(|&x| x != 0).collect()),
        (Column::Bool(v), Dtype::Int64) => Column::Int64(v.iter().map(|&b| i64::from(b)).collect()),
        (Column::Object(v), Dtype::Float64) => {
            let mut out = Vec::with_capacity(v.len());
            for item in v {
                out.push(match item {
                    Scalar::None => f64::NAN,
                    // Python's `float(str)`: digits of every script, Unicode white space,
                    // underscores between digits; the message shows `repr`.
                    Scalar::Str(s) => py_float(s)?,
                    other => other.as_number().unwrap_or(f64::NAN),
                });
            }
            Column::Float64(out)
        }
        // numpy casts the object array under a `str` Series element by element; a
        // missing value is NaN there.
        (Column::Str(v), Dtype::Float64) => Column::Float64(
            v.iter()
                .map(|item| item.as_deref().map_or(Ok(f64::NAN), py_float))
                .collect::<Result<_, _>>()?,
        ),
        (Column::Str(v), Dtype::Int64) => Column::Int64(
            v.iter()
                .map(|item| match item {
                    Some(s) => py_int(s),
                    None => Err(Error::Value(
                        "cannot convert float NaN to integer".to_owned(),
                    )),
                })
                .collect::<Result<_, _>>()?,
        ),
        (Column::Str(v), Dtype::Bool) => Column::Bool(
            v.iter()
                .map(|item| item.as_ref().is_none_or(|s| !s.is_empty()))
                .collect(),
        ),
        (Column::Object(v), Dtype::Int64) => {
            Column::Int64(v.iter().map(object_to_int).collect::<Result<_, _>>()?)
        }
        (Column::Object(v), Dtype::Bool) => Column::Bool(v.iter().map(object_truth).collect()),
        (
            Column::Float64(_) | Column::Int64(_) | Column::Bool(_) | Column::Object(_),
            Dtype::Str,
        ) => Column::Str(values.to_objects().iter().map(object_to_str).collect()),
        _ => cast_values(values, target)?,
    })
}

/// Returns Python's `float(text)` with its `ValueError`.
fn py_float(text: &str) -> Result<f64, Error> {
    eos_pvlib::pystr::float(text).map_err(|e| Error::Value(e.to_string()))
}

/// Returns Python's `int(text)` as numpy's cast to int64 takes it (`PyNumber_Long`, then
/// `PyLong_AsLong`).
fn py_int(text: &str) -> Result<i64, Error> {
    use eos_pvlib::pystr::IntError;
    eos_pvlib::pystr::int(text).map_err(|e| match e {
        IntError::Overflow => Error::Overflow(e.to_string()),
        IntError::Invalid(_) | IntError::Digits(_) => Error::Value(e.to_string()),
    })
}

/// Returns `int(value)` of a Python object for numpy's cast of an object array to int64.
///
/// # Errors
///
/// The exceptions of `int()`, and `OverflowError` outside int64.
fn object_to_int(value: &Scalar) -> Result<i64, Error> {
    match value {
        Scalar::None => Err(Error::Type(
            "int() argument must be a string, a bytes-like object or a real number, not \
             'NoneType'"
                .to_owned(),
        )),
        Scalar::Bool(b) | Scalar::NpBool(b) => Ok(i64::from(*b)),
        Scalar::Int(i) | Scalar::NpInt64(i) => Ok(*i),
        Scalar::Float(x) | Scalar::NpFloat64(x) => {
            if x.is_nan() {
                Err(Error::Value(
                    "cannot convert float NaN to integer".to_owned(),
                ))
            } else if x.is_infinite() {
                Err(Error::Overflow(
                    "cannot convert float infinity to integer".to_owned(),
                ))
            } else {
                // `int(x)` truncates; outside int64 the C long overflows.
                let whole = x.trunc();
                if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&whole) {
                    Ok(float_to_int(whole))
                } else {
                    Err(Error::Overflow(
                        "Python int too large to convert to C long".to_owned(),
                    ))
                }
            }
        }
        Scalar::Str(s) => py_int(s),
    }
}

/// Returns `bool(value)` of a Python object (`PyObject_IsTrue`): `None`, zeros and the
/// empty string are false, NaN is true.
pub(crate) fn object_truth(value: &Scalar) -> bool {
    match value {
        Scalar::None => false,
        Scalar::Bool(b) | Scalar::NpBool(b) => *b,
        Scalar::Int(i) | Scalar::NpInt64(i) => *i != 0,
        Scalar::Float(x) | Scalar::NpFloat64(x) => *x != 0.0,
        Scalar::Str(s) => !s.is_empty(),
    }
}

/// Returns `str(value)` of an element for `astype(str)` (`lib.ensure_string_array`):
/// `None` and NaN stay missing, floats are written as `repr`, bools as `True` and
/// `False`.
fn object_to_str(value: &Scalar) -> Option<String> {
    match value {
        Scalar::None => None,
        Scalar::Float(x) | Scalar::NpFloat64(x) if x.is_nan() => None,
        Scalar::Float(x) | Scalar::NpFloat64(x) => Some(eos_pvlib::pystr::float_repr(*x)),
        Scalar::Int(i) | Scalar::NpInt64(i) => Some(i.to_string()),
        Scalar::Bool(b) | Scalar::NpBool(b) => Some(if *b { "True" } else { "False" }.to_owned()),
        Scalar::Str(s) => Some(s.clone()),
    }
}

/// A value of an object or `str` column, for [`Series::to_numeric`].
enum Item<'a> {
    Missing,
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(&'a str),
}

/// Returns the numbers of object or `str` values (`lib.maybe_convert_numeric` with
/// `coerce_numeric=True`), see [`Series::to_numeric`].
///
/// # Errors
///
/// [`Error::NotPorted`] for a uint64 result.
fn numeric_values<'a>(items: impl Iterator<Item = Item<'a>>) -> Result<Column, Error> {
    let (mut floats, mut ints, mut bools) = (Vec::new(), Vec::new(), Vec::new());
    let (mut float, mut null, mut int, mut boolean, mut unsigned, mut signed) =
        (false, false, false, false, false, false);
    for item in items {
        let (x, i, b) = match item {
            Item::Missing => {
                null = true;
                (f64::NAN, 0, false)
            }
            Item::Bool(b) => {
                boolean = true;
                (f64::from(u8::from(b)), i64::from(b), b)
            }
            Item::Int(i) => {
                int = true;
                signed |= i < 0;
                #[allow(clippy::cast_precision_loss)]
                let x = i as f64;
                (x, i, false)
            }
            Item::Float(x) => {
                float = true;
                null |= x.is_nan();
                (x, 0, false)
            }
            Item::Text(text) => match numeric_text(text) {
                None => {
                    null = true;
                    (f64::NAN, 0, false)
                }
                Some((x, None)) => {
                    float = true;
                    (x, 0, false)
                }
                Some((x, Some(whole))) => {
                    // `seen.saw_int(int(val))`, then the int64 and uint64 ranges.
                    int = true;
                    signed |= whole < 0;
                    unsigned |= whole > i128::from(i64::MAX);
                    float |= whole < i128::from(i64::MIN) || whole > i128::from(u64::MAX);
                    (x, i64::try_from(whole).unwrap_or(0), false)
                }
            },
        };
        floats.push(x);
        ints.push(i);
        bools.push(b);
    }
    Ok(if float || null || (unsigned && signed) {
        Column::Float64(floats)
    } else if unsigned {
        return Err(Error::NotPorted(
            "to_numeric with a uint64 result (an int past 2**63 - 1)".to_owned(),
        ));
    } else if int || !boolean {
        Column::Int64(ints)
    } else {
        Column::Bool(bools)
    })
}

/// The digits Python's `int()` of a string accepts (`sys.int_info.default_max_str_digits`).
const PY_INT_MAX_STR_DIGITS: usize = 4300;

/// Returns the number of a string as pandas' `floatify` reads it, and the whole number
/// of an int string (no point, no exponent; Python's `int(val)`, saturated past i128).
///
/// `precise_xstrtod` skips ASCII white space (` `, `\t`, `\n`, `\v`, `\f`, `\r`) at both
/// ends and reads `[+-]digits[.digits][(e|E)[+-]digits]` with a digit in the mantissa;
/// the value is the correctly rounded one (it equals Python's `float` on 20000 random
/// strings of up to 25 digits). Else the whole text, in any case, may be `inf`,
/// `infinity`, signed or not. Anything else is not a number (`None`).
fn numeric_text(text: &str) -> Option<(f64, Option<i128>)> {
    let body = text.trim_matches(|c| matches!(c, ' ' | '\t' | '\n' | '\x0b' | '\x0c' | '\r'));
    let bytes = body.as_bytes();
    let digits_from = |k: usize| {
        bytes.get(k..).map_or(0, |rest| {
            rest.iter().take_while(|b| b.is_ascii_digit()).count()
        })
    };
    let mut k = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let sign_end = k;
    let whole = digits_from(k);
    k = k.saturating_add(whole);
    let mut point = false;
    let mut fraction = 0;
    if bytes.get(k) == Some(&b'.') {
        point = true;
        fraction = digits_from(k.saturating_add(1));
        k = k.saturating_add(1).saturating_add(fraction);
    }
    let mut exponent = false;
    if whole.saturating_add(fraction) > 0 && matches!(bytes.get(k), Some(b'e' | b'E')) {
        let mut e = k.saturating_add(1);
        e = e.saturating_add(usize::from(matches!(bytes.get(e), Some(b'+' | b'-'))));
        let count = digits_from(e);
        if count == 0 {
            return None;
        }
        exponent = true;
        k = e.saturating_add(count);
    }
    if whole.saturating_add(fraction) > 0 && k == bytes.len() {
        let value = body.parse::<f64>().ok()?;
        if point || exponent {
            return Some((value, None));
        }
        // Python's `int()` refuses more digits than its limit, leading zeros counted:
        // pandas then coerces the value.
        if whole > PY_INT_MAX_STR_DIGITS {
            return None;
        }
        let digits = body.get(sign_end..)?.trim_start_matches('0');
        let magnitude = if digits.len() > 30 {
            i128::MAX
        } else {
            digits.parse::<i128>().unwrap_or(0)
        };
        let negative = bytes.first() == Some(&b'-');
        return Some((
            value,
            Some(if negative {
                magnitude.saturating_neg()
            } else {
                magnitude
            }),
        ));
    }
    let lower = text.to_ascii_lowercase();
    let unsigned = lower.strip_prefix(['+', '-']).unwrap_or(&lower);
    if unsigned == "inf" || unsigned == "infinity" {
        let negative = lower.starts_with('-');
        return Some((
            if negative {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            },
            None,
        ));
    }
    None
}

/// Converts a finite float to int64 as numpy's cast does on x86-64: truncation, and
/// `i64::MIN` outside the range (the result of the processor instruction).
fn float_to_int(x: f64) -> i64 {
    if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&x) {
        #[allow(clippy::cast_possible_truncation)]
        let truncated = x as i64;
        truncated
    } else {
        i64::MIN
    }
}

/// Returns the values where the condition holds, else those of `other`.
///
/// # Errors
///
/// `ValueError("Length of values (3) does not match length of index (2)")` if `other`
/// or the condition is not as long as the values.
fn select(condition: &[bool], values: &Column, other: &Column) -> Result<Column, Error> {
    for len in [other.len(), condition.len()] {
        if len != values.len() {
            return Err(Error::Value(format!(
                "Length of values ({len}) does not match length of index ({})",
                values.len()
            )));
        }
    }
    fn pick<T: Clone>(condition: &[bool], a: &[T], b: &[T]) -> Vec<T> {
        condition
            .iter()
            .zip(a.iter().zip(b))
            .map(|(&c, (x, y))| if c { x.clone() } else { y.clone() })
            .collect()
    }
    Ok(match (values, other) {
        (Column::Float64(a), Column::Float64(b)) => Column::Float64(pick(condition, a, b)),
        (Column::Int64(a), Column::Int64(b)) => Column::Int64(pick(condition, a, b)),
        (Column::Bool(a), Column::Bool(b)) => Column::Bool(pick(condition, a, b)),
        (Column::Str(a), Column::Str(b)) => Column::Str(pick(condition, a, b)),
        _ => Column::Object(pick(condition, &values.to_objects(), &other.to_objects())),
    })
}

/// Returns `values <cmp> scalar` element by element as float comparisons (NaN false).
fn compare_scalar(
    values: &Column,
    s: &Scalar,
    cmp: fn(f64, f64) -> bool,
) -> Result<Vec<bool>, Error> {
    let Some(bound) = s.as_number() else {
        return Err(Error::NotPorted("a bound that is not a number".to_owned()));
    };
    match values {
        Column::Float64(v) => Ok(v.iter().map(|&x| cmp(x, bound)).collect()),
        Column::Int64(v) => Ok(v.iter().map(|&x| int_compare(x, s, cmp)).collect()),
        other => Err(Error::NotPorted(format!(
            "clip of {}",
            other.dtype().name()
        ))),
    }
}

/// Compares an int64 value with a number as numpy does: with an int exactly, with a
/// float after converting the int to float64.
#[allow(clippy::cast_precision_loss)]
fn int_compare(x: i64, s: &Scalar, cmp: fn(f64, f64) -> bool) -> bool {
    match s.as_int() {
        Some(i) => {
            let order = x.cmp(&i);
            let (a, b) = match order {
                std::cmp::Ordering::Less => (0.0, 1.0),
                std::cmp::Ordering::Equal => (0.0, 0.0),
                std::cmp::Ordering::Greater => (1.0, 0.0),
            };
            cmp(a, b)
        }
        None => cmp(x as f64, s.as_number().unwrap_or(f64::NAN)),
    }
}

/// Applies a binary operator element by element (numpy's rules for the element types).
fn elementwise(op: BinaryOp, a: &Column, b: &Column) -> Result<Column, Error> {
    use BinaryOp as O;
    if op.is_logical() {
        let (Column::Bool(x), Column::Bool(y)) = (a, b) else {
            return Err(Error::NotPorted(
                "logical operators of other dtypes than bool".to_owned(),
            ));
        };
        return Ok(Column::Bool(
            x.iter()
                .zip(y)
                .map(|(&p, &q)| if op == O::And { p && q } else { p || q })
                .collect(),
        ));
    }
    match (a, b) {
        (Column::Bool(x), Column::Bool(y)) if matches!(op, O::Add | O::Sub | O::Mul | O::Div) => {
            match op {
                // numpy: `+` of bools is `or`, `*` is `and`, `-` raises.
                O::Add => Ok(Column::Bool(
                    x.iter().zip(y).map(|(&p, &q)| p || q).collect(),
                )),
                O::Mul => Ok(Column::Bool(
                    x.iter().zip(y).map(|(&p, &q)| p && q).collect(),
                )),
                O::Sub => Err(Error::Type(
                    "numpy boolean subtract, the `-` operator, is not supported, use the \
                     bitwise_xor, the `^` operator, or the logical_xor function instead."
                        .to_owned(),
                )),
                _ => Err(Error::NotImplemented(
                    "operator 'truediv' not implemented for bool dtypes".to_owned(),
                )),
            }
        }
        // numpy promotes bool to the other operand's type: int64, or float64 below.
        (Column::Int64(_), Column::Bool(y)) => elementwise(
            op,
            a,
            &Column::Int64(y.iter().map(|&q| i64::from(q)).collect()),
        ),
        (Column::Bool(x), Column::Int64(_)) => elementwise(
            op,
            &Column::Int64(x.iter().map(|&p| i64::from(p)).collect()),
            b,
        ),
        (Column::Int64(x), Column::Int64(y)) => Ok(match op {
            O::Add => Column::Int64(x.iter().zip(y).map(|(p, q)| p.wrapping_add(*q)).collect()),
            O::Sub => Column::Int64(x.iter().zip(y).map(|(p, q)| p.wrapping_sub(*q)).collect()),
            O::Mul => Column::Int64(x.iter().zip(y).map(|(p, q)| p.wrapping_mul(*q)).collect()),
            #[allow(clippy::cast_precision_loss)]
            O::Div => Column::Float64(
                x.iter()
                    .zip(y)
                    .map(|(&p, &q)| p as f64 / q as f64)
                    .collect(),
            ),
            _ => Column::Bool(x.iter().zip(y).map(|(p, q)| int_cmp(op, *p, *q)).collect()),
        }),
        _ => {
            let (Some(x), Some(y)) = (float_operand(a), float_operand(b)) else {
                return Err(Error::NotPorted(format!(
                    "operators between {} and {}",
                    a.dtype().name(),
                    b.dtype().name()
                )));
            };
            Ok(match op {
                O::Add => Column::Float64(x.iter().zip(&y).map(|(p, q)| p + q).collect()),
                O::Sub => Column::Float64(x.iter().zip(&y).map(|(p, q)| p - q).collect()),
                O::Mul => Column::Float64(x.iter().zip(&y).map(|(p, q)| p * q).collect()),
                O::Div => Column::Float64(x.iter().zip(&y).map(|(p, q)| p / q).collect()),
                // The comparisons; the logical operators returned above.
                _ => Column::Bool(
                    x.iter()
                        .zip(&y)
                        .map(|(&p, &q)| float_cmp(op, p, q))
                        .collect(),
                ),
            })
        }
    }
}

/// Compares two floats (NaN compares unequal to everything).
fn float_cmp(op: BinaryOp, p: f64, q: f64) -> bool {
    match op {
        BinaryOp::Lt => p < q,
        BinaryOp::Le => p <= q,
        BinaryOp::Gt => p > q,
        BinaryOp::Ge => p >= q,
        BinaryOp::Eq => p == q,
        _ => p != q,
    }
}

/// Compares two ints.
fn int_cmp(op: BinaryOp, p: i64, q: i64) -> bool {
    match op {
        BinaryOp::Lt => p < q,
        BinaryOp::Le => p <= q,
        BinaryOp::Gt => p > q,
        BinaryOp::Ge => p >= q,
        BinaryOp::Eq => p == q,
        _ => p != q,
    }
}

/// Returns float64 operands of numpy arithmetic: float64 itself, int64 converted. bool
/// is not an operand here (pandas has rules of its own for it).
fn float_operand(column: &Column) -> Option<Vec<f64>> {
    match column {
        Column::Float64(_) | Column::Int64(_) => column.to_f64(),
        Column::Bool(v) => Some(v.iter().map(|&b| f64::from(u8::from(b))).collect()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `Series([0, 0], index=[1, 1]).sort_values()` keeps every position: pandas returns
    /// a view with the same index (`s.index.is_(t.index)`), which `concat(axis=1,
    /// join="inner")` then counts once; a changed order is a new index.
    #[test]
    fn sort_values_in_order_keeps_the_index_itself() {
        let index = Index::new(Column::Int64(vec![1, 1]), Scalar::None);
        let same = Series::new(Column::Int64(vec![0, 0]), Some(index.clone()), Scalar::None);
        let turned = Series::new(Column::Int64(vec![1, 0]), Some(index), Scalar::None);
        assert!(same.is_ok() && turned.is_ok());
        let (Ok(same), Ok(turned)) = (same, turned) else {
            return;
        };
        let sorted = same.sort_values(true);
        assert!(
            matches!(&sorted, Ok(t) if t.index.is_(&same.index)),
            "{sorted:?}"
        );
        let sorted = turned.sort_values(true);
        assert!(
            matches!(&sorted, Ok(t) if !t.index.is_(&turned.index)),
            "{sorted:?}"
        );
    }

    /// pandas gives uint64 for an int string past `2**63 - 1` without a negative or
    /// missing value (`['9223372036854775808']` alone, with `'1'`, up to
    /// `'18446744073709551615'`); the port has no uint64 column, so it refuses them.
    #[test]
    fn to_numeric_of_a_uint64_result_is_not_ported() {
        let inputs: [&[&str]; 3] = [
            &["9223372036854775808"],
            &["9223372036854775808", "1"],
            &["18446744073709551615"],
        ];
        for input in inputs {
            let texts = input.iter().map(|t| Some((*t).to_owned())).collect();
            let series = Series::new(Column::Str(texts), None, Scalar::None);
            assert!(series.is_ok(), "{series:?}");
            let Ok(series) = series else { return };
            let result = series.to_numeric();
            assert!(
                matches!(result, Err(Error::NotPorted(_))),
                "{input:?}: {result:?}"
            );
        }
    }

    /// pandas fails inside `where` of int64 with a whole float past int64: `AssertionError`
    /// for `2**63`, `ValueError("Invalid integer data type 'O'.")` for `1e300`.
    #[test]
    fn where_of_int64_with_a_whole_float_past_int64_is_not_ported() {
        let series = Series::new(Column::Int64(vec![0, 5]), None, Scalar::None);
        assert!(series.is_ok(), "{series:?}");
        let Ok(series) = series else { return };
        for other in [9.223_372_036_854_776e18, 1e300] {
            let result = series.where_(&[false, true], &WhereOther::Scalar(Scalar::Float(other)));
            assert!(
                matches!(result, Err(Error::NotPorted(_))),
                "{other}: {result:?}"
            );
        }
    }
}
