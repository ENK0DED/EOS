//! The values of a Series, an Index or one column of a DataFrame, with their dtype.

use crate::error::Error;
use crate::scalar::{Scalar, int_equals_float};

/// The resolution of a `datetime64` or `timedelta64` dtype.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeUnit {
    /// Seconds (`[s]`).
    Seconds,
    /// Milliseconds (`[ms]`).
    Milliseconds,
    /// Microseconds (`[us]`, the default of pandas 3 for parsed text).
    Microseconds,
    /// Nanoseconds (`[ns]`).
    Nanoseconds,
}

impl TimeUnit {
    /// Returns numpy's code of the unit (`"ns"`).
    #[must_use]
    pub fn code(self) -> &'static str {
        match self {
            Self::Seconds => "s",
            Self::Milliseconds => "ms",
            Self::Microseconds => "us",
            Self::Nanoseconds => "ns",
        }
    }

    /// Returns the unit of numpy's code.
    #[must_use]
    pub fn from_code(code: &str) -> Option<Self> {
        Some(match code {
            "s" => Self::Seconds,
            "ms" => Self::Milliseconds,
            "us" => Self::Microseconds,
            "ns" => Self::Nanoseconds,
            _ => return None,
        })
    }
}

/// The value numpy stores for NaT in a `datetime64` or `timedelta64` array.
pub const NAT: i64 = i64::MIN;

/// A dtype of the reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dtype {
    /// `float64`.
    Float64,
    /// `int64`.
    Int64,
    /// `bool`.
    Bool,
    /// `object`.
    Object,
    /// `str`: `StringDtype(storage="python", na_value=nan)`, the default for text.
    Str,
    /// `datetime64[unit]` without a time zone. A zone-aware dtype (part 2 of the port)
    /// becomes a variant of its own with the zone, next to this one.
    Datetime64(TimeUnit),
    /// `timedelta64[unit]`.
    Timedelta64(TimeUnit),
}

impl Dtype {
    /// Returns pandas' name of the dtype (`str(dtype)`).
    #[must_use]
    pub fn name(self) -> String {
        match self {
            Self::Float64 => "float64".to_owned(),
            Self::Int64 => "int64".to_owned(),
            Self::Bool => "bool".to_owned(),
            Self::Object => "object".to_owned(),
            Self::Str => "str".to_owned(),
            Self::Datetime64(unit) => format!("datetime64[{}]", unit.code()),
            Self::Timedelta64(unit) => format!("timedelta64[{}]", unit.code()),
        }
    }

    /// Returns the dtype of pandas' name.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "float64" => Self::Float64,
            "int64" => Self::Int64,
            "bool" => Self::Bool,
            "object" => Self::Object,
            "str" => Self::Str,
            _ => {
                if let Some(unit) = name
                    .strip_prefix("datetime64[")
                    .and_then(|r| r.strip_suffix(']'))
                {
                    Self::Datetime64(TimeUnit::from_code(unit)?)
                } else {
                    let unit = name
                        .strip_prefix("timedelta64[")
                        .and_then(|r| r.strip_suffix(']'))?;
                    Self::Timedelta64(TimeUnit::from_code(unit)?)
                }
            }
        })
    }

    /// Returns whether the dtype is a number type of numpy (`float64`, `int64`, `bool`).
    #[must_use]
    pub fn is_numeric(self) -> bool {
        matches!(self, Self::Float64 | Self::Int64 | Self::Bool)
    }
}

/// The values of one column, with their dtype.
#[derive(Clone, Debug, PartialEq)]
pub enum Column {
    /// `float64`; NaN is missing.
    Float64(Vec<f64>),
    /// `int64`; nothing is missing.
    Int64(Vec<i64>),
    /// `bool`; nothing is missing.
    Bool(Vec<bool>),
    /// `object`: Python values; `None` and NaN are missing.
    Object(Vec<Scalar>),
    /// `str`: strings, `None` for a missing value (NaN in pandas).
    Str(Vec<Option<String>>),
    /// `datetime64[unit]`: counts of the unit since 1970; [`NAT`] is missing.
    Datetime64(TimeUnit, Vec<i64>),
    /// `timedelta64[unit]`: counts of the unit; [`NAT`] is missing.
    Timedelta64(TimeUnit, Vec<i64>),
}

impl Column {
    /// Returns the dtype.
    #[must_use]
    pub fn dtype(&self) -> Dtype {
        match self {
            Self::Float64(_) => Dtype::Float64,
            Self::Int64(_) => Dtype::Int64,
            Self::Bool(_) => Dtype::Bool,
            Self::Object(_) => Dtype::Object,
            Self::Str(_) => Dtype::Str,
            Self::Datetime64(unit, _) => Dtype::Datetime64(*unit),
            Self::Timedelta64(unit, _) => Dtype::Timedelta64(*unit),
        }
    }

    /// Returns the number of values.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Float64(v) => v.len(),
            Self::Int64(v) | Self::Datetime64(_, v) | Self::Timedelta64(_, v) => v.len(),
            Self::Bool(v) => v.len(),
            Self::Object(v) => v.len(),
            Self::Str(v) => v.len(),
        }
    }

    /// Returns whether there are no values.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns an empty column of a dtype.
    #[must_use]
    pub fn empty(dtype: Dtype) -> Self {
        match dtype {
            Dtype::Float64 => Self::Float64(Vec::new()),
            Dtype::Int64 => Self::Int64(Vec::new()),
            Dtype::Bool => Self::Bool(Vec::new()),
            Dtype::Object => Self::Object(Vec::new()),
            Dtype::Str => Self::Str(Vec::new()),
            Dtype::Datetime64(unit) => Self::Datetime64(unit, Vec::new()),
            Dtype::Timedelta64(unit) => Self::Timedelta64(unit, Vec::new()),
        }
    }

    /// Returns whether the value at `i` is missing (`isna`).
    #[must_use]
    ///
    /// A position past the end is not missing.
    pub fn is_na(&self, i: usize) -> bool {
        match self {
            Self::Float64(v) => v.get(i).is_some_and(|x| x.is_nan()),
            Self::Int64(_) | Self::Bool(_) => false,
            Self::Object(v) => v.get(i).is_some_and(Scalar::is_na),
            Self::Str(v) => v.get(i).is_some_and(Option::is_none),
            Self::Datetime64(_, v) | Self::Timedelta64(_, v) => v.get(i) == Some(&NAT),
        }
    }

    /// Returns `isna` of every value.
    #[must_use]
    pub fn na_mask(&self) -> Vec<bool> {
        (0..self.len()).map(|i| self.is_na(i)).collect()
    }

    /// Returns the value at `i` as `Series.iloc[i]` returns it: an `np.float64`,
    /// `np.int64` or `np.bool_` of a numpy dtype, the Python object of `object`, the
    /// string (or the float NaN) of `str`.
    ///
    /// # Errors
    ///
    /// `IndexError("index 5 is out of bounds for axis 0 with size 5")` for a position
    /// past the end, as numpy raises it; [`Error::NotPorted`] for `datetime64` and
    /// `timedelta64`, whose elements are `Timestamp` and `Timedelta` (part 2 of the
    /// port).
    pub fn get(&self, i: usize) -> Result<Scalar, Error> {
        let out_of_bounds = || {
            Error::Index(format!(
                "index {i} is out of bounds for axis 0 with size {}",
                self.len()
            ))
        };
        Ok(match self {
            Self::Float64(v) => Scalar::NpFloat64(*v.get(i).ok_or_else(out_of_bounds)?),
            Self::Int64(v) => Scalar::NpInt64(*v.get(i).ok_or_else(out_of_bounds)?),
            Self::Bool(v) => Scalar::NpBool(*v.get(i).ok_or_else(out_of_bounds)?),
            Self::Object(v) => v.get(i).ok_or_else(out_of_bounds)?.clone(),
            Self::Str(v) => v
                .get(i)
                .ok_or_else(out_of_bounds)?
                .clone()
                .map_or(Scalar::Float(f64::NAN), Scalar::Str),
            Self::Datetime64(..) | Self::Timedelta64(..) => {
                return Err(Error::NotPorted(
                    "elements of datetime64 and timedelta64 (Timestamp, Timedelta)".to_owned(),
                ));
            }
        })
    }

    /// Returns the values at `positions` (`ndarray.take`).
    ///
    /// # Errors
    ///
    /// `IndexError("index 3 is out of bounds for axis 0 with size 3")` for the first
    /// position past the end, as numpy raises it.
    pub fn take(&self, positions: &[usize]) -> Result<Self, Error> {
        if let Some(&p) = positions.iter().find(|&&p| p >= self.len()) {
            return Err(Error::Index(format!(
                "index {p} is out of bounds for axis 0 with size {}",
                self.len()
            )));
        }
        Ok(self.take_in_range(positions))
    }

    /// Returns the values at `positions`, which the caller computed from this column:
    /// a position past the end is left out.
    pub(crate) fn take_in_range(&self, positions: &[usize]) -> Self {
        fn pick<T: Clone>(v: &[T], positions: &[usize]) -> Vec<T> {
            positions
                .iter()
                .filter_map(|&p| v.get(p).cloned())
                .collect()
        }
        match self {
            Self::Float64(v) => Self::Float64(pick(v, positions)),
            Self::Int64(v) => Self::Int64(pick(v, positions)),
            Self::Bool(v) => Self::Bool(pick(v, positions)),
            Self::Object(v) => Self::Object(pick(v, positions)),
            Self::Str(v) => Self::Str(pick(v, positions)),
            Self::Datetime64(u, v) => Self::Datetime64(*u, pick(v, positions)),
            Self::Timedelta64(u, v) => Self::Timedelta64(*u, pick(v, positions)),
        }
    }

    /// Returns the values where `mask` is true (`ndarray[mask]`).
    ///
    /// # Errors
    ///
    /// `IndexError("boolean index did not match indexed array along axis 0; size of
    /// axis is 3 but size of corresponding boolean axis is 1")` if `mask` is not as long
    /// as the column, as numpy raises it.
    pub fn filter(&self, mask: &[bool]) -> Result<Self, Error> {
        if mask.len() != self.len() {
            return Err(Error::Index(format!(
                "boolean index did not match indexed array along axis 0; size of axis is {} \
                 but size of corresponding boolean axis is {}",
                self.len(),
                mask.len()
            )));
        }
        Ok(self.take_in_range(&mask_positions(mask)))
    }

    /// Returns the values at `positions`, a missing value where a position is `None`:
    /// `algorithms.take_nd` with `allow_fill`, as `reindex` and alignment use it.
    ///
    /// Without a missing position the dtype stays. With one it is promoted for the
    /// fill value (`maybe_promote`): NaN (`fill` is `None`) turns `int64` into
    /// `float64` and `bool` into `object`; an int fill keeps `int64`, a bool fill keeps
    /// `bool`; any other combination is `object`, except that a number keeps `float64`.
    #[must_use]
    pub fn take_or_fill(&self, positions: &[Option<usize>], fill: Option<&Scalar>) -> Self {
        if positions.iter().all(Option::is_some) {
            let all: Vec<usize> = positions.iter().flatten().copied().collect();
            return self.take_in_range(&all);
        }
        let nan = Scalar::Float(f64::NAN);
        let fill = fill.unwrap_or(&nan);
        let target = promote(self.dtype(), fill);
        let promoted = self.cast_for_fill(target);
        promoted.fill_positions(positions, fill)
    }

    /// Returns the column converted to the dtype that [`promote`] chose.
    fn cast_for_fill(&self, target: Dtype) -> Self {
        if self.dtype() == target {
            return self.clone();
        }
        match (self, target) {
            #[allow(clippy::cast_precision_loss)]
            (Self::Int64(v), Dtype::Float64) => {
                Self::Float64(v.iter().map(|&x| x as f64).collect())
            }
            (Self::Bool(v), Dtype::Float64) => {
                Self::Float64(v.iter().map(|&b| if b { 1.0 } else { 0.0 }).collect())
            }
            (_, Dtype::Object) => Self::Object(self.to_objects()),
            _ => self.clone(),
        }
    }

    /// Returns the values as Python objects, as `astype(object)` holds them.
    #[must_use]
    pub fn to_objects(&self) -> Vec<Scalar> {
        match self {
            Self::Float64(v) => v.iter().map(|&x| Scalar::Float(x)).collect(),
            Self::Int64(v) => v.iter().map(|&x| Scalar::Int(x)).collect(),
            Self::Bool(v) => v.iter().map(|&x| Scalar::Bool(x)).collect(),
            Self::Object(v) => v.clone(),
            Self::Str(v) => v
                .iter()
                .map(|s| s.clone().map_or(Scalar::Float(f64::NAN), Scalar::Str))
                .collect(),
            // Timestamps are part 2; the counts stand in for them.
            Self::Datetime64(_, v) | Self::Timedelta64(_, v) => {
                v.iter().map(|&x| Scalar::Int(x)).collect()
            }
        }
    }

    /// Writes `fill` where a position is `None` (or past the end), into a column of the
    /// promoted dtype.
    fn fill_positions(&self, positions: &[Option<usize>], fill: &Scalar) -> Self {
        match self {
            Self::Float64(v) => {
                let f = fill.as_number().unwrap_or(f64::NAN);
                Self::Float64(
                    positions
                        .iter()
                        .map(|p| p.and_then(|p| v.get(p).copied()).unwrap_or(f))
                        .collect(),
                )
            }
            Self::Int64(v) => {
                let f = fill.as_int().unwrap_or(0);
                Self::Int64(
                    positions
                        .iter()
                        .map(|p| p.and_then(|p| v.get(p).copied()).unwrap_or(f))
                        .collect(),
                )
            }
            Self::Bool(v) => {
                let f = matches!(fill, Scalar::Bool(true) | Scalar::NpBool(true));
                Self::Bool(
                    positions
                        .iter()
                        .map(|p| p.and_then(|p| v.get(p).copied()).unwrap_or(f))
                        .collect(),
                )
            }
            Self::Object(v) => Self::Object(
                positions
                    .iter()
                    .map(|p| {
                        p.and_then(|p| v.get(p).cloned())
                            .unwrap_or_else(|| fill.clone())
                    })
                    .collect(),
            ),
            Self::Str(v) => {
                let f = match fill {
                    Scalar::Str(s) => Some(s.clone()),
                    _ => None,
                };
                Self::Str(
                    positions
                        .iter()
                        .map(|p| {
                            p.and_then(|p| v.get(p).cloned())
                                .unwrap_or_else(|| f.clone())
                        })
                        .collect(),
                )
            }
            Self::Datetime64(u, v) => Self::Datetime64(
                *u,
                positions
                    .iter()
                    .map(|p| p.and_then(|p| v.get(p).copied()).unwrap_or(NAT))
                    .collect(),
            ),
            Self::Timedelta64(u, v) => Self::Timedelta64(
                *u,
                positions
                    .iter()
                    .map(|p| p.and_then(|p| v.get(p).copied()).unwrap_or(NAT))
                    .collect(),
            ),
        }
    }

    /// Returns whether the value at `i` equals a label, as an Index looks it up: numbers
    /// by value across int and float (NaN finds NaN), strings by text. A position past
    /// the end equals nothing.
    #[must_use]
    pub fn label_eq(&self, i: usize, label: &Scalar) -> bool {
        match self {
            Self::Float64(v) => v.get(i).is_some_and(|&y| match label {
                Scalar::Int(j) | Scalar::NpInt64(j) => int_equals_float(*j, y),
                Scalar::Float(x) | Scalar::NpFloat64(x) => y == *x || (y.is_nan() && x.is_nan()),
                _ => false,
            }),
            Self::Int64(v) => v.get(i).is_some_and(|&y| match label {
                Scalar::Int(j) | Scalar::NpInt64(j) => y == *j,
                Scalar::Float(x) | Scalar::NpFloat64(x) => int_equals_float(y, *x),
                _ => false,
            }),
            Self::Bool(v) => v
                .get(i)
                .is_some_and(|y| matches!(label, Scalar::Bool(b) | Scalar::NpBool(b) if b == y)),
            Self::Object(v) => v.get(i).is_some_and(|y| y.table_eq(label)),
            Self::Str(v) => match (v.get(i), label) {
                (Some(Some(s)), Scalar::Str(l)) => s == l,
                (Some(None), l) => l.is_na(),
                _ => false,
            },
            Self::Datetime64(..) | Self::Timedelta64(..) => false,
        }
    }

    /// Returns the values as floats for numeric work: `float64` itself, `int64` and
    /// `bool` converted (`astype("f8")`). `None` for other dtypes.
    #[must_use]
    pub fn to_f64(&self) -> Option<Vec<f64>> {
        match self {
            Self::Float64(v) => Some(v.clone()),
            #[allow(clippy::cast_precision_loss)]
            Self::Int64(v) => Some(v.iter().map(|&x| x as f64).collect()),
            Self::Bool(v) => Some(v.iter().map(|&b| if b { 1.0 } else { 0.0 }).collect()),
            _ => None,
        }
    }
}

/// Returns the dtype of values of `dtype` with `fill` set into them where something is
/// missing (`pandas.core.dtypes.cast.maybe_promote`).
#[must_use]
pub fn promote(dtype: Dtype, fill: &Scalar) -> Dtype {
    match dtype {
        Dtype::Float64 => {
            if fill.as_number().is_some() && !fill.is_bool() {
                Dtype::Float64
            } else {
                Dtype::Object
            }
        }
        Dtype::Int64 => {
            if fill.as_int().is_some() {
                Dtype::Int64
            } else if fill.as_float().is_some() {
                Dtype::Float64
            } else {
                Dtype::Object
            }
        }
        Dtype::Bool => {
            if fill.is_bool() {
                Dtype::Bool
            } else {
                Dtype::Object
            }
        }
        Dtype::Str => {
            if matches!(fill, Scalar::Str(_)) || fill.is_na() {
                Dtype::Str
            } else {
                Dtype::Object
            }
        }
        Dtype::Object | Dtype::Datetime64(_) | Dtype::Timedelta64(_) => dtype,
    }
}

/// Returns the positions where `mask` is true.
pub(crate) fn mask_positions(mask: &[bool]) -> Vec<usize> {
    mask.iter()
        .enumerate()
        .filter_map(|(i, &keep)| keep.then_some(i))
        .collect()
}

/// Checks that a boolean mask is as long as what it selects from.
///
/// # Errors
///
/// `IndexError("Boolean index has wrong length: 1 instead of 3")`, as pandas'
/// `check_bool_indexer` raises it.
pub(crate) fn check_mask(mask: &[bool], len: usize) -> Result<(), Error> {
    if mask.len() == len {
        Ok(())
    } else {
        Err(Error::Index(format!(
            "Boolean index has wrong length: {} instead of {len}",
            mask.len()
        )))
    }
}
