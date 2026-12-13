//! `Series.groupby(keys)` and `DataFrame.groupby(keys)` with the aggregations the
//! reference uses (`pandas/core/groupby/`, the Cython kernels of
//! `pandas/_libs/groupby.pyx`).

use eos_numeric::np;

use crate::column::Column;
use crate::error::Error;
use crate::frame::{Block, DataFrame};
use crate::index::{Index, compare, same_label};
use crate::scalar::{Scalar, str_repr};
use crate::series::{Series, infer_column};

/// What a groupby groups by (`Grouping`, `_convert_grouper`).
#[derive(Clone, Debug, PartialEq)]
pub enum Grouper {
    /// An array or a list of keys: one per value, in their order. The scalar is the name
    /// of the result index (`None` for an array). Object keys of strings give a `str`
    /// index (`Index._with_infer`).
    Array(Column, Scalar),
    /// An Index of keys: one per value, in their order; the result index keeps its dtype
    /// (an object Index of strings stays object) and takes its name.
    Index(Index),
    /// A column label of the grouped frame (`frame.groupby("x")`): `ValueError` if it is
    /// also the name of the index, else the values of that column, as a Series of keys
    /// on the same index. Of a Series, the label groups by the index if it is its name.
    Column(Scalar),
    /// A Series of keys: aligned on the labels of the grouped object (`reindex` unless
    /// the indexes are equal), so a label it lacks is a missing key and int64 keys become
    /// float64. The result index takes its name.
    Series(Series),
    /// `level=0`: the labels of the grouped object's index, with its name.
    Level,
}

/// The keys of a grouper resolved for the grouped object.
struct Keys {
    /// One key per row.
    values: Column,
    /// The name of the result index.
    name: Scalar,
    /// Whether the uniques of object keys are inferred (`Index._with_infer` of an
    /// array); the uniques of an Index keep its dtype.
    infer: bool,
}

/// Returns the keys of `grouper` for an object of `index`, the columns of `frame` for a
/// [`Grouper::Column`] of a frame.
fn resolve(grouper: &Grouper, index: &Index, frame: Option<&DataFrame>) -> Result<Keys, Error> {
    let same_length = |n: usize| {
        if n == index.len() {
            Ok(())
        } else {
            Err(Error::Value(
                "Grouper and axis must be same length".to_owned(),
            ))
        }
    };
    match grouper {
        Grouper::Array(keys, name) => {
            same_length(keys.len())?;
            Ok(Keys {
                values: keys.clone(),
                name: name.clone(),
                infer: true,
            })
        }
        Grouper::Index(keys) => {
            same_length(keys.len())?;
            Ok(Keys {
                values: keys.column(),
                name: keys.name.clone(),
                infer: false,
            })
        }
        Grouper::Series(keys) => {
            let values = if keys.index.same_labels(index) {
                keys.values.clone()
            } else {
                keys.reindex(index, false, None, None)?.values
            };
            Ok(Keys {
                values,
                name: keys.name.clone(),
                infer: true,
            })
        }
        Grouper::Level => Ok(Keys {
            values: index.column(),
            name: index.name.clone(),
            infer: false,
        }),
        Grouper::Column(label) => {
            let level = !matches!(label, Scalar::None) && index.name.py_eq(label);
            let column = frame.filter(|f| !f.columns().positions(label).is_empty());
            match (column, level) {
                (Some(_), true) => Err(ambiguous(label)),
                (Some(frame), false) => {
                    resolve(&Grouper::Series(frame.column(label)?), index, None)
                }
                (None, true) => resolve(&Grouper::Level, index, None),
                (None, false) => Err(Error::key(&label.repr())),
            }
        }
    }
}

/// Returns pandas' `ValueError` of a label that is a column and the name of the index
/// (`_check_label_or_level_ambiguity`), the label written with `str()`.
pub(crate) fn ambiguous(label: &Scalar) -> Error {
    let shown = match label {
        Scalar::Str(text) => text.clone(),
        other => other.repr(),
    };
    Error::Value(format!(
        "'{shown}' is both an index level and a column label, which is ambiguous."
    ))
}

/// The groups of a Series: one code per value, the keys in their sorted order.
#[derive(Clone, Debug, PartialEq)]
pub struct Groups {
    /// The group of each value, `None` for a missing key (`dropna=True` leaves it out).
    pub codes: Vec<Option<usize>>,
    /// The keys, sorted (`sort=True`), as the index of an aggregation.
    pub keys: Index,
}

/// Returns the groups of `keys` (`factorize(keys, sort=True)` with missing keys left
/// out).
///
/// # Errors
///
/// [`Error::NotPorted`] for keys that do not compare.
pub fn group(keys: &Column, name: Scalar) -> Result<Groups, Error> {
    group_keys(keys, name, true)
}

/// Returns the groups of `keys`, the uniques of object keys inferred if `infer`.
fn group_keys(keys: &Column, name: Scalar, infer: bool) -> Result<Groups, Error> {
    let n = keys.len();
    let mut uniques: Vec<usize> = Vec::new();
    let mut first_code: Vec<Option<usize>> = Vec::with_capacity(n);
    for i in 0..n {
        if keys.is_na(i) {
            first_code.push(None);
            continue;
        }
        match uniques.iter().position(|&u| same_label(keys, u, keys, i)) {
            Some(c) => first_code.push(Some(c)),
            None => {
                first_code.push(Some(uniques.len()));
                uniques.push(i);
            }
        }
    }
    // (code of first appearance, position of the key), sorted by key.
    let mut order: Vec<(usize, usize)> = uniques.iter().copied().enumerate().collect();
    let mut failed = false;
    order.sort_by(|&(_, a), &(_, b)| {
        compare(keys, a, b).unwrap_or_else(|| {
            failed = true;
            std::cmp::Ordering::Equal
        })
    });
    if failed {
        return Err(Error::NotPorted(
            "group keys that do not compare".to_owned(),
        ));
    }
    let mut rank = vec![0; uniques.len()];
    for (r, &(c, _)) in order.iter().enumerate() {
        if let Some(slot) = rank.get_mut(c) {
            *slot = r;
        }
    }
    let codes = first_code
        .iter()
        .map(|c| c.and_then(|c| rank.get(c).copied()))
        .collect();
    let sorted: Vec<usize> = order.iter().map(|&(_, position)| position).collect();
    // `Index._with_infer` of the uniques: object keys of strings give a `str` index.
    let uniques = match keys.take_in_range(&sorted) {
        Column::Object(values) if infer => infer_column(values),
        other => other,
    };
    Ok(Groups {
        codes,
        keys: Index::new(uniques, name),
    })
}

/// An aggregation of a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Aggregation {
    /// `sum()`: `group_sum`, a Kahan sum for floats.
    Sum,
    /// `mean()`: `group_mean`, a Kahan sum divided by the count.
    Mean,
    /// `count()`: the values present, int64.
    Count,
    /// `size()`: all values, int64.
    Size,
    /// `max()`: `group_max`, the first of equal values (a zero keeps its sign), NaN for
    /// a group without a value present; bool and int64 keep their dtype.
    Max,
    /// `min()`: `group_min`, see [`Aggregation::Max`].
    Min,
}

/// Returns the Kahan sums and counts of `group_sum` (`reset` of the compensation when
/// it is not finite) or of `group_mean` (when it is NaN).
fn kahan(
    values: &[f64],
    codes: &[Option<usize>],
    groups: usize,
    mean: bool,
) -> (Vec<f64>, Vec<i64>) {
    let mut sums = vec![0.0_f64; groups];
    let mut compensation = vec![0.0_f64; groups];
    let mut nobs = vec![0_i64; groups];
    for (&val, &code) in values.iter().zip(codes) {
        let Some(g) = code else { continue };
        if val.is_nan() {
            continue;
        }
        let (Some(sum), Some(comp), Some(count)) =
            (sums.get_mut(g), compensation.get_mut(g), nobs.get_mut(g))
        else {
            continue;
        };
        *count = count.saturating_add(1);
        let y = val - *comp;
        let t = *sum + y;
        *comp = t - *sum - y;
        let reset = if mean {
            comp.is_nan()
        } else {
            !comp.is_finite()
        };
        if reset {
            *comp = 0.0;
        }
        *sum = t;
    }
    (sums, nobs)
}

/// What `_reduceat_aggregate` sees of the array that holds a column: pandas aggregates a
/// Series' array or a frame's block (`grouped_reduce`) as a whole.
#[derive(Clone, Copy, Debug)]
struct Layout {
    /// Whether a value of the array is NaN (of any column of the block): pandas then
    /// takes the Cython kernels for every column of it.
    nan: bool,
    /// The step between the rows of the array in elements ([`Series::stride`], the row
    /// stride of a block): `np.maximum.reduceat` and `np.minimum.reduceat` take numpy's
    /// strided loop if it is not 1.
    stride: isize,
}

impl Layout {
    /// Returns the layout of a Series' array.
    fn of_series(series: &Series) -> Self {
        Self {
            nan: has_nan(&series.values),
            stride: series.stride,
        }
    }
}

/// Returns whether a float64 column holds NaN.
fn has_nan(values: &Column) -> bool {
    matches!(values, Column::Float64(v) if v.iter().any(|x| x.is_nan()))
}

/// Returns the sums of `np.add.reduceat` over the groups if pandas takes that path
/// (`BaseGrouper._reduceat_aggregate`): the codes do not decrease (missing keys first),
/// some value has a key, and no value of the array is NaN (`nan`). Groups without values
/// sum to 0.
fn reduceat_sums(
    values: &[f64],
    codes: &[Option<usize>],
    groups: usize,
    nan: bool,
) -> Option<Vec<f64>> {
    let (missing, starts, present) = segments(codes, nan)?;
    let values = values.get(missing..)?;
    let starts: Vec<isize> = starts
        .iter()
        .map(|&i| isize::try_from(i).unwrap_or(isize::MAX))
        .collect();
    let sums_of_segments = np::add_reduceat(values, &starts).ok()?;
    let mut sums = vec![0.0; groups];
    for (&start, sum) in starts.iter().zip(sums_of_segments) {
        let group = usize::try_from(start).ok().and_then(|s| present.get(s));
        if let Some(slot) = group.and_then(|&g| sums.get_mut(g)) {
            *slot = sum;
        }
    }
    Some(sums)
}

/// Returns the segments of `_reduceat_aggregate`: the count of rows with a missing key
/// at the front, the start of each group's run after them and the group of each of
/// those rows; `None` where pandas takes the Cython kernel instead (keys not sorted, a
/// missing key after a present one, a NaN in the array (`nan`), no rows).
fn segments(codes: &[Option<usize>], nan: bool) -> Option<(usize, Vec<usize>, Vec<usize>)> {
    let missing = codes.iter().take_while(|c| c.is_none()).count();
    let present: Vec<usize> = codes
        .get(missing..)?
        .iter()
        .map(|c| c.ok_or(()))
        .collect::<Result<_, _>>()
        .ok()?;
    if present.is_empty() || present.windows(2).any(|w| matches!(w, [a, b] if b < a)) || nan {
        return None;
    }
    let starts = (0..present.len())
        .filter(|&i| i == 0 || present.get(i) != i.checked_sub(1).and_then(|j| present.get(j)))
        .collect();
    Some((missing, starts, present))
}

/// Returns `np.maximum.reduceat` or `np.minimum.reduceat` of float64 values in the
/// segments of [`segments`]: each group reduced like a one-dimensional array
/// ([`np::max`]), or like a view ([`np::max_strided`]) if the rows of the array are not
/// next to each other; NaN for a group without rows.
fn reduceat_extremes(
    values: &[f64],
    codes: &[Option<usize>],
    groups: usize,
    max: bool,
    layout: Layout,
) -> Option<Vec<f64>> {
    let (missing, starts, present) = segments(codes, layout.nan)?;
    let values = values.get(missing..)?;
    let mut out = vec![f64::NAN; groups];
    for (k, &start) in starts.iter().enumerate() {
        let end = starts
            .get(k.saturating_add(1))
            .copied()
            .unwrap_or(values.len());
        let segment = values.get(start..end)?;
        let extreme = match (max, layout.stride == 1) {
            (true, true) => np::max(segment),
            (false, true) => np::min(segment),
            (true, false) => np::max_strided(segment),
            (false, false) => np::min_strided(segment),
        };
        if let (Some(slot), Some(value)) =
            (present.get(start).and_then(|&g| out.get_mut(g)), extreme)
        {
            *slot = value;
        }
    }
    Some(out)
}

/// Returns the number of values of each group.
fn size_of_groups(codes: &[Option<usize>], groups: usize) -> Vec<i64> {
    let mut sizes = vec![0_i64; groups];
    for &g in codes.iter().flatten() {
        if let Some(size) = sizes.get_mut(g) {
            *size = size.saturating_add(1);
        }
    }
    sizes
}

/// Returns `series.groupby(grouper).<how>()`: the groups sorted by key, a missing key
/// left out, the result named like the Series and indexed by the keys (object keys of
/// strings give a `str` index, as `Index._with_infer` does).
///
/// `sum` of float64 adds each group with `np.add.reduceat` if the keys are sorted and
/// no value is NaN (`_reduceat_aggregate`), else with the Kahan sum of `group_sum`
/// (int64 adds in int64); `mean` is that sum over the count, NaN for none.
///
/// # Errors
///
/// `ValueError("Grouper and axis must be same length")` for an array of another length;
/// [`Error::NotPorted`] for other dtypes and keys that do not compare.
pub fn aggregate(series: &Series, grouper: &Grouper, how: Aggregation) -> Result<Series, Error> {
    let keys = resolve(grouper, &series.index, None)?;
    let groups = group_keys(&keys.values, keys.name, keys.infer)?;
    let values = aggregate_column(&series.values, &groups, how, Layout::of_series(series))?;
    // pandas 3 names `size()` like the Series, too.
    Ok(Series {
        values,
        index: groups.keys,
        name: series.name.clone(),
        stride: 1,
    })
}

/// Returns `frame.groupby(grouper).size()`: an int64 Series of the rows of each group,
/// missing keys left out, indexed by the sorted keys with the name of the grouper (a
/// column label as [`Grouper::Column`]), and unnamed: pandas names only the `size()` of
/// a Series.
///
/// # Errors
///
/// See [`aggregate`].
pub fn size_frame(frame: &DataFrame, grouper: &Grouper) -> Result<Series, Error> {
    let keys = resolve(grouper, frame.index(), Some(frame))?;
    let groups = group_keys(&keys.values, keys.name, keys.infer)?;
    let keys = keys.values;
    let layout = Layout {
        nan: false,
        stride: 1,
    };
    let values = aggregate_column(&keys, &groups, Aggregation::Size, layout)?;
    Ok(Series {
        values,
        index: groups.keys,
        name: Scalar::None,
        stride: 1,
    })
}

/// Returns `max()` or `min()` of a column over the groups: for float64 values of sorted
/// keys without NaN in the array `np.maximum.reduceat` or `np.minimum.reduceat`
/// (`_reduceat_aggregate`, whose
/// loop decides the sign of a zero), else `group_max`/`group_min` (the first of equal
/// values). bool and int64 give the same either way.
fn extremes(values: &Column, groups: &Groups, max: bool, layout: Layout) -> Result<Column, Error> {
    let n = groups.keys.len();
    let wins = |a: f64, b: f64| if max { a > b } else { a < b };
    Ok(match values {
        Column::Float64(v)
            if let Some(out) = reduceat_extremes(v, &groups.codes, n, max, layout) =>
        {
            Column::Float64(out)
        }
        Column::Float64(v) => {
            let start = if max {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            };
            let mut out = vec![start; n];
            let mut seen = vec![false; n];
            for (code, &x) in groups.codes.iter().zip(v) {
                if let Some(g) = *code
                    && !x.is_nan()
                    && let (Some(o), Some(s)) = (out.get_mut(g), seen.get_mut(g))
                {
                    *s = true;
                    if wins(x, *o) {
                        *o = x;
                    }
                }
            }
            Column::Float64(
                out.into_iter()
                    .zip(seen)
                    .map(|(o, s)| if s { o } else { f64::NAN })
                    .collect(),
            )
        }
        Column::Int64(v) => {
            let mut out = vec![if max { i64::MIN } else { i64::MAX }; n];
            for (code, &x) in groups.codes.iter().zip(v) {
                if let Some(o) = code.and_then(|g| out.get_mut(g))
                    && (if max { x > *o } else { x < *o })
                {
                    *o = x;
                }
            }
            Column::Int64(out)
        }
        // pandas reduces bool as uint8: max is any, min is all of the group.
        Column::Bool(v) => {
            let mut out = vec![!max; n];
            for (code, &x) in groups.codes.iter().zip(v) {
                if let Some(o) = code.and_then(|g| out.get_mut(g)) {
                    *o = if max { *o || x } else { *o && x };
                }
            }
            Column::Bool(out)
        }
        other => {
            return Err(Error::NotPorted(format!(
                "groupby max and min of {}",
                other.dtype().name()
            )));
        }
    })
}

/// Returns one aggregation of a column over the groups; `layout` is that of the array
/// that holds the column.
fn aggregate_column(
    values: &Column,
    groups: &Groups,
    how: Aggregation,
    layout: Layout,
) -> Result<Column, Error> {
    let n = groups.keys.len();
    Ok(match how {
        Aggregation::Size | Aggregation::Count => {
            let mut counts = vec![0_i64; n];
            for (i, code) in groups.codes.iter().enumerate() {
                if let Some(count) = code.and_then(|g| counts.get_mut(g))
                    && (how == Aggregation::Size || !values.is_na(i))
                {
                    *count = count.saturating_add(1);
                }
            }
            Column::Int64(counts)
        }
        Aggregation::Max | Aggregation::Min => {
            extremes(values, groups, how == Aggregation::Max, layout)?
        }
        Aggregation::Sum => match values {
            Column::Float64(v) => Column::Float64(
                reduceat_sums(v, &groups.codes, n, layout.nan)
                    .unwrap_or_else(|| kahan(v, &groups.codes, n, false).0),
            ),
            Column::Int64(v) => {
                let mut sums = vec![0_i64; n];
                for (code, &x) in groups.codes.iter().zip(v) {
                    if let Some(sum) = code.and_then(|g| sums.get_mut(g)) {
                        *sum = sum.wrapping_add(x);
                    }
                }
                Column::Int64(sums)
            }
            other => {
                return Err(Error::NotPorted(format!(
                    "groupby sum of {}",
                    other.dtype().name()
                )));
            }
        },
        Aggregation::Mean => {
            let floats = match values {
                Column::Float64(_) | Column::Int64(_) => values.to_f64().unwrap_or_default(),
                other => {
                    return Err(Error::NotPorted(format!(
                        "groupby mean of {}",
                        other.dtype().name()
                    )));
                }
            };
            let (sums, nobs) = match reduceat_sums(&floats, &groups.codes, n, layout.nan) {
                // Without NaN every value of a group counts.
                Some(sums) => (sums, size_of_groups(&groups.codes, n)),
                None => kahan(&floats, &groups.codes, n, true),
            };
            #[allow(clippy::cast_precision_loss)]
            Column::Float64(
                sums.iter()
                    .zip(&nobs)
                    .map(|(&s, &c)| if c == 0 { f64::NAN } else { s / c as f64 })
                    .collect(),
            )
        }
    })
}

/// Returns `frame.groupby(grouper).<how>()`: every column aggregated, the group keys as
/// index, the column labels kept, and the blocks of the frame, each a new array of
/// `columns x groups` in Fortran order (the Cython kernels fill `groups x columns` in C
/// order, which pandas transposes into the block), in C order where pandas takes
/// `_reduceat_aggregate` (sorted keys, no NaN in the block). `size()` of a frame is a
/// Series in pandas: [`size_frame`].
///
/// # Errors
///
/// See [`aggregate`].
pub fn aggregate_frame(
    frame: &DataFrame,
    grouper: &Grouper,
    how: Aggregation,
) -> Result<DataFrame, Error> {
    if how == Aggregation::Size {
        return Err(Error::NotPorted(
            "size() of a frame groupby is a Series: call size_frame".to_owned(),
        ));
    }
    if matches!(grouper, Grouper::Column(_)) {
        return Err(Error::NotPorted(
            "an aggregation of a frame by a column label (pandas leaves that column out)"
                .to_owned(),
        ));
    }
    let keys = resolve(grouper, frame.index(), Some(frame))?;
    let groups = group_keys(&keys.values, keys.name, keys.infer)?;
    let columns = frame.data();
    // The layout of each block, and of each column the layout of its block.
    let layouts: Vec<Layout> = frame
        .blocks()
        .iter()
        .map(|block| Layout {
            nan: block
                .columns
                .iter()
                .any(|&c| columns.get(c).is_some_and(has_nan)),
            stride: block.strides[1],
        })
        .collect();
    let mut column_layout = vec![
        Layout {
            nan: false,
            stride: 1,
        };
        columns.len()
    ];
    for (block, layout) in frame.blocks().iter().zip(&layouts) {
        for &c in &block.columns {
            if let Some(slot) = column_layout.get_mut(c) {
                *slot = *layout;
            }
        }
    }
    let data = columns
        .iter()
        .zip(&column_layout)
        .map(|(column, layout)| aggregate_column(column, &groups, how, *layout))
        .collect::<Result<Vec<_>, _>>()?;
    let rows = isize::try_from(groups.keys.len()).unwrap_or(isize::MAX);
    let blocks = frame
        .blocks()
        .iter()
        .zip(&layouts)
        .map(|(block, layout)| {
            let numeric = block
                .columns
                .first()
                .and_then(|&c| columns.get(c))
                .is_some_and(|c| {
                    matches!(c, Column::Float64(_) | Column::Int64(_) | Column::Bool(_))
                });
            let reduceat = numeric
                && matches!(
                    how,
                    Aggregation::Sum | Aggregation::Mean | Aggregation::Max | Aggregation::Min
                )
                && segments(&groups.codes, layout.nan).is_some();
            // `_reduceat_aggregate` and the count kernel (`count_level_2d`) fill a new
            // array of `columns x groups` (C order); the Cython kernels fill
            // `groups x columns`, transposed into the block.
            let strides = if reduceat || how == Aggregation::Count {
                [rows, 1]
            } else {
                [
                    1,
                    isize::try_from(block.columns.len()).unwrap_or(isize::MAX),
                ]
            };
            Block {
                columns: block.columns.clone(),
                strides,
            }
        })
        .collect();
    DataFrame::from_blocks(groups.keys, frame.columns().clone(), data, blocks)
}

/// The kind of an Index built from a list of labels (`Index(list)`, pandas 3).
#[derive(Clone, Copy, PartialEq, Eq)]
enum LabelKind {
    /// Strings and missing values, at least one string: `str`, a missing value NaN.
    Str,
    /// Ints only: int64.
    Int,
    /// Bools only: bool.
    Bool,
    /// Ints, floats and `None`, not only ints and not only `None`: float64, `None` as
    /// NaN.
    Float,
    /// Anything else: object, the labels as they are.
    Object,
}

/// Returns the kind `Index(labels)` infers.
fn label_kind(labels: &[Scalar]) -> LabelKind {
    let all = |f: fn(&Scalar) -> bool| labels.iter().all(f);
    let any = |f: fn(&Scalar) -> bool| labels.iter().any(f);
    fn int(s: &Scalar) -> bool {
        matches!(s, Scalar::Int(_) | Scalar::NpInt64(_))
    }
    fn float(s: &Scalar) -> bool {
        matches!(s, Scalar::Float(_) | Scalar::NpFloat64(_))
    }
    if labels.is_empty() {
        LabelKind::Object
    } else if all(|s| matches!(s, Scalar::Str(_)) || s.is_na())
        && any(|s| matches!(s, Scalar::Str(_)))
    {
        LabelKind::Str
    } else if all(int) {
        LabelKind::Int
    } else if all(Scalar::is_bool) {
        LabelKind::Bool
    } else if all(|s| int(s) || float(s) || matches!(s, Scalar::None))
        && !all(|s| matches!(s, Scalar::None))
    {
        LabelKind::Float
    } else {
        LabelKind::Object
    }
}

/// Returns a label as the Index of `kind` holds it, for `list(index)`.
fn as_label(label: &Scalar, kind: LabelKind) -> Scalar {
    match (kind, label) {
        (LabelKind::Str | LabelKind::Float, s) if s.is_na() => Scalar::Float(f64::NAN),
        #[allow(clippy::cast_precision_loss)]
        (LabelKind::Float, Scalar::Int(i) | Scalar::NpInt64(i)) => Scalar::Float(*i as f64),
        (LabelKind::Float, Scalar::NpFloat64(x)) => Scalar::Float(*x),
        (LabelKind::Int, Scalar::NpInt64(i)) => Scalar::Int(*i),
        (LabelKind::Bool, Scalar::NpBool(b)) => Scalar::Bool(*b),
        (_, other) => other.clone(),
    }
}

/// Returns `KeyError("Label(s) [...] do not exist")` if a label is not a column of the
/// frame (`Index(list(labels)).difference(columns, sort=True)` of `agg_dict_like`): the
/// labels as `Index(list)` infers them (strings with `None` are `str`, so `None` is
/// shown as `nan`; ints with `None` float64), once each, sorted by `safe_sort`: numbers
/// (bools among them) in order, then strings, then missing values in their order
/// (`_sort_mixed`; a sort that compares them all gives the same order).
///
/// # Errors
///
/// That `KeyError`.
fn missing_labels(frame: &DataFrame, labels: &[Scalar]) -> Result<(), Error> {
    let kind = label_kind(labels);
    let mut missing: Vec<Scalar> = Vec::new();
    for label in labels.iter().map(|l| as_label(l, kind)) {
        if frame.columns().positions(&label).is_empty()
            && !missing.iter().any(|m| m.table_eq(&label))
        {
            missing.push(label);
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let (strings, rest): (Vec<Scalar>, Vec<Scalar>) = missing
        .into_iter()
        .partition(|s| matches!(s, Scalar::Str(_)));
    let (nulls, mut numbers): (Vec<Scalar>, Vec<Scalar>) =
        rest.into_iter().partition(Scalar::is_na);
    let mut strings: Vec<String> = strings
        .into_iter()
        .filter_map(|s| match s {
            Scalar::Str(text) => Some(text),
            _ => None,
        })
        .collect();
    strings.sort();
    numbers.sort_by(|a, b| a.number_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let shown: Vec<String> = numbers
        .iter()
        .map(Scalar::repr)
        .chain(strings.iter().map(|s| str_repr(s)))
        .chain(nulls.iter().map(Scalar::repr))
        .collect();
    Err(Error::Key(str_repr(&format!(
        "Label(s) [{}] do not exist",
        shown.join(", ")
    ))))
}

/// Returns `frame.groupby(grouper).agg(name=(column, how), ...)`: one column per named
/// aggregation in the order given, each a block of its own (pandas concatenates the
/// results), the group keys as index.
///
/// pandas checks every specification before it aggregates (`reconstruct_func`,
/// `normalize_dictlike_arg`).
///
/// # Errors
///
/// `TypeError("Must provide 'func' or tuples of '(column, aggfunc).")` for no
/// aggregation; `KeyError("Label(s) [...] do not exist")` with every column the frame
/// lacks, once each and sorted as pandas sorts them (see `missing_labels`); see
/// [`aggregate`]. `InvalidIndexError("Reindexing only valid with uniquely valued Index
/// objects")` for one function of the columns `None` and NaN.
pub fn named_aggregate(
    frame: &DataFrame,
    grouper: &Grouper,
    aggregations: &[(Scalar, Scalar, Aggregation)],
) -> Result<DataFrame, Error> {
    let keys = resolve(grouper, frame.index(), Some(frame))?;
    if aggregations.is_empty() {
        return Err(Error::Type(
            "Must provide 'func' or tuples of '(column, aggfunc).".to_owned(),
        ));
    }
    // `normalize_keyword_aggregation` numbers repeated `(column, func)` pairs, then looks
    // them up in a MultiIndex of the pairs: `None` and a NaN column of one function are
    // two pairs to Python but one label to that index.
    let nan = |s: &Scalar| s.as_float().is_some_and(f64::is_nan);
    for (_, a, how_a) in aggregations {
        let collides = matches!(a, Scalar::None)
            && aggregations
                .iter()
                .any(|(_, b, how_b)| how_a == how_b && nan(b));
        if collides {
            return Err(Error::InvalidIndex(
                "Reindexing only valid with uniquely valued Index objects".to_owned(),
            ));
        }
    }
    let labels: Vec<Scalar> = aggregations.iter().map(|(_, c, _)| c.clone()).collect();
    missing_labels(frame, &labels)?;
    let mut columns = Vec::with_capacity(aggregations.len());
    for (_, column, _) in aggregations {
        columns.push(frame.column(column)?);
    }
    let groups = group_keys(&keys.values, keys.name, keys.infer)?;
    let mut data = Vec::with_capacity(aggregations.len());
    for (series, (_, _, how)) in columns.iter().zip(aggregations) {
        // pandas aggregates the column as a Series (`agg_dict_like`): a view of its block.
        data.push(aggregate_column(
            &series.values,
            &groups,
            *how,
            Layout::of_series(series),
        )?);
    }
    let names = aggregations
        .iter()
        .map(|(name, _, _)| name.clone())
        .collect();
    let rows = isize::try_from(groups.keys.len()).unwrap_or(isize::MAX);
    let blocks = (0..data.len())
        .map(|c| Block {
            columns: vec![c],
            strides: [rows, 1],
        })
        .collect();
    DataFrame::from_blocks(
        groups.keys,
        Index::new(infer_column(names), Scalar::None),
        data,
        blocks,
    )
}

/// Returns `frame.groupby([keys...]).cumcount()`: for each row the number of rows before
/// it with the same keys, int64 with the index of the frame; float64 with NaN where a key
/// is missing (the row belongs to no group).
///
/// # Errors
///
/// `ValueError("Grouper and axis must be same length")`; `ValueError("No group keys
/// passed!")` for no keys and a frame with rows (`get_grouper`; without rows pandas
/// groups by an empty key).
pub fn cumcount(index: &Index, keys: &[Column]) -> Result<Series, Error> {
    let n = index.len();
    if keys.is_empty() && n > 0 {
        return Err(Error::Value("No group keys passed!".to_owned()));
    }
    if keys.iter().any(|k| k.len() != n) {
        return Err(Error::Value(
            "Grouper and axis must be same length".to_owned(),
        ));
    }
    let missing = |i: usize| keys.iter().any(|k| k.is_na(i));
    let same = |i: usize, j: usize| keys.iter().all(|k| same_label(k, i, k, j));
    let mut firsts: Vec<(usize, i64)> = Vec::new();
    let mut counts: Vec<Option<i64>> = Vec::with_capacity(n);
    for i in 0..n {
        if missing(i) {
            counts.push(None);
            continue;
        }
        match firsts.iter_mut().find(|(first, _)| same(*first, i)) {
            Some((_, seen)) => {
                counts.push(Some(*seen));
                *seen = seen.saturating_add(1);
            }
            None => {
                counts.push(Some(0));
                firsts.push((i, 1));
            }
        }
    }
    #[allow(clippy::cast_precision_loss)]
    let values = if counts.iter().all(Option::is_some) {
        Column::Int64(counts.into_iter().flatten().collect())
    } else {
        Column::Float64(
            counts
                .into_iter()
                .map(|c| c.map_or(f64::NAN, |c| c as f64))
                .collect(),
        )
    };
    Ok(Series {
        values,
        index: index.clone(),
        name: Scalar::None,
        stride: 1,
    })
}

/// Returns `series.groupby(keys).transform("mean")`: the mean of each value's group in
/// its place, NaN for a missing key, with the index and name of the Series.
///
/// # Errors
///
/// See [`aggregate`].
pub fn transform_mean(series: &Series, grouper: &Grouper) -> Result<Series, Error> {
    let means = aggregate(series, grouper, Aggregation::Mean)?;
    let keys = resolve(grouper, &series.index, None)?;
    let groups = group_keys(&keys.values, Scalar::None, keys.infer)?;
    let Column::Float64(m) = &means.values else {
        return Err(Error::NotPorted("transform of other dtypes".to_owned()));
    };
    let values = groups
        .codes
        .iter()
        .map(|c| c.and_then(|g| m.get(g).copied()).unwrap_or(f64::NAN))
        .collect();
    Ok(series.with_values(Column::Float64(values)))
}
