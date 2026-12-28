//! The time series the data layer returns where Python returns a `pandas.Series` with a
//! `DatetimeIndex` in UTC: instants in microseconds and one typed column.
//!
//! Only what the data layer does with series is ported: building a series from record
//! values (`pd.Series(values, index=pd.to_datetime(dates, utc=True))` and its dtype
//! inference), `pd.to_numeric(series, errors="coerce")` and `to_numpy()`.

use std::sync::Arc;

use eos_pydantic::value::{Int, Value};
use eos_time::datetime::DateTime;

use crate::error::Result;
use crate::timestamp::datetime_utc;

/// The values of a series, by dtype.
#[derive(Clone, Debug)]
pub enum Column {
    /// `float64`; NaN is missing.
    Float(Vec<f64>),
    /// `int64`.
    Int(Vec<i64>),
    /// `bool`.
    Bool(Vec<bool>),
    /// `str` (pandas' default string dtype); `None` is missing. Equal neighbours of a
    /// resampled series share their text.
    Str(Vec<Option<Arc<str>>>),
    /// `object`.
    Object(Vec<Value>),
}

impl Column {
    /// `str(series.dtype)`.
    #[must_use]
    pub fn dtype(&self) -> &'static str {
        match self {
            Self::Float(_) => "float64",
            Self::Int(_) => "int64",
            Self::Bool(_) => "bool",
            Self::Str(_) => "str",
            Self::Object(_) => "object",
        }
    }

    /// The number of values.
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::Float(v) => v.len(),
            Self::Int(v) => v.len(),
            Self::Bool(v) => v.len(),
            Self::Str(v) => v.len(),
            Self::Object(v) => v.len(),
        }
    }

    /// The bytes of text its values take when every one owns its text.
    pub(crate) fn text_bytes(&self) -> usize {
        match self {
            Self::Str(v) => v.iter().flatten().map(|text| text.len()).sum(),
            Self::Object(v) => v.iter().map(crate::resample::text_bytes).sum(),
            _ => 0,
        }
    }

    /// Whether there are no values.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The value at `i` as Python object (`series.iloc[i]`, `.tolist()` element); NaN of a
    /// float column stays a float NaN, a missing string is NaN.
    #[must_use]
    pub fn get(&self, i: usize) -> Option<Value> {
        Some(match self {
            Self::Float(v) => Value::Float(*v.get(i)?),
            Self::Int(v) => Value::Int(Int::Small(*v.get(i)?)),
            Self::Bool(v) => Value::Bool(*v.get(i)?),
            Self::Str(v) => match v.get(i)? {
                Some(s) => Value::Str(s.to_string()),
                None => Value::Float(f64::NAN),
            },
            Self::Object(v) => v.get(i)?.clone(),
        })
    }

    /// All values as Python objects (`series.tolist()`).
    #[must_use]
    pub fn to_values(&self) -> Vec<Value> {
        (0..self.len()).filter_map(|i| self.get(i)).collect()
    }

    /// `pd.Series(values)`: the dtype pandas infers for a list of Python objects.
    #[must_use]
    pub fn infer(values: Vec<Value>) -> Self {
        if values.is_empty() {
            return Self::Object(values);
        }
        let (mut floats, mut nones, mut bools, mut strs, mut other) = (0, 0, 0, 0, 0);
        for value in &values {
            match value {
                Value::None => nones += 1,
                Value::Float(_) => floats += 1,
                Value::Int(Int::Small(_)) => {}
                Value::Bool(_) => bools += 1,
                Value::Str(_) => strs += 1,
                _ => other += 1,
            }
        }
        let n = values.len();
        if other == 0 && bools == 0 && strs == 0 && nones < n {
            if floats == 0 && nones == 0 {
                return Self::Int(
                    values
                        .iter()
                        .map(|v| match v {
                            Value::Int(Int::Small(i)) => *i,
                            _ => 0,
                        })
                        .collect(),
                );
            }
            return Self::Float(values.iter().map(number_or_nan).collect());
        }
        if bools == n {
            return Self::Bool(
                values
                    .iter()
                    .map(|v| matches!(v, Value::Bool(true)))
                    .collect(),
            );
        }
        if strs > 0 && strs + nones == n {
            return Self::Str(
                values
                    .into_iter()
                    .map(|v| match v {
                        Value::Str(s) => Some(s.into()),
                        _ => None,
                    })
                    .collect(),
            );
        }
        Self::Object(values)
    }

    /// `pd.to_numeric(series, errors="coerce")`.
    #[must_use]
    pub fn to_numeric(&self) -> Self {
        let items: Vec<Numeric> = match self {
            Self::Float(_) | Self::Int(_) | Self::Bool(_) => return self.clone(),
            Self::Str(v) => v
                .iter()
                .map(|s| s.as_deref().map_or(Numeric::Nan, parse_numeric))
                .collect(),
            Self::Object(v) => v.iter().map(numeric_of).collect(),
        };
        if items.iter().all(|n| matches!(n, Numeric::Int(_))) {
            return Self::Int(
                items
                    .iter()
                    .map(|n| match n {
                        Numeric::Int(i) => *i,
                        _ => 0,
                    })
                    .collect(),
            );
        }
        #[allow(clippy::cast_precision_loss)]
        Self::Float(items.iter().map(|n| n.as_float()).collect())
    }

    /// The values as floats (a numeric column), NaN for missing.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn as_floats(&self) -> Vec<f64> {
        match self {
            Self::Float(v) => v.clone(),
            Self::Int(v) => v.iter().map(|i| *i as f64).collect(),
            Self::Bool(v) => v.iter().map(|b| if *b { 1.0 } else { 0.0 }).collect(),
            Self::Str(_) | Self::Object(_) => match self.to_numeric() {
                Self::Float(v) => v,
                other => other.as_floats(),
            },
        }
    }

    /// The column with the values at `positions` (`series.iloc[positions]`).
    #[must_use]
    pub fn take(&self, positions: &[usize]) -> Self {
        fn pick<T: Clone>(v: &[T], positions: &[usize]) -> Vec<T> {
            positions
                .iter()
                .filter_map(|p| v.get(*p).cloned())
                .collect()
        }
        match self {
            Self::Float(v) => Self::Float(pick(v, positions)),
            Self::Int(v) => Self::Int(pick(v, positions)),
            Self::Bool(v) => Self::Bool(pick(v, positions)),
            Self::Str(v) => Self::Str(pick(v, positions)),
            Self::Object(v) => Self::Object(pick(v, positions)),
        }
    }

    /// `pd.concat([a, b])` of two columns: the common dtype.
    #[must_use]
    pub fn concat(&self, other: &Self) -> Self {
        match (self, other) {
            (Self::Float(a), Self::Float(b)) => Self::Float([a.as_slice(), b].concat()),
            (Self::Int(a), Self::Int(b)) => Self::Int([a.as_slice(), b].concat()),
            (Self::Bool(a), Self::Bool(b)) => Self::Bool([a.as_slice(), b].concat()),
            (Self::Str(a), Self::Str(b)) => Self::Str([a.as_slice(), b].concat()),
            (Self::Float(_) | Self::Int(_), Self::Float(_) | Self::Int(_)) => {
                Self::Float([self.as_floats(), other.as_floats()].concat())
            }
            _ => Self::Object([self.to_values(), other.to_values()].concat()),
        }
    }

    /// `series.to_numpy()` as `key_to_array` returns it: a float array with NaN becomes an
    /// object array with `None` there.
    #[must_use]
    pub fn to_array(&self) -> Self {
        match self {
            Self::Float(v) if v.iter().any(|f| f.is_nan()) => Self::Object(
                v.iter()
                    .map(|f| {
                        if f.is_nan() {
                            Value::None
                        } else {
                            Value::Float(*f)
                        }
                    })
                    .collect(),
            ),
            // The array of a string series is one of objects, NaN for missing.
            Self::Str(_) => Self::Object(self.to_values()),
            other => other.clone(),
        }
    }
}

/// A number of `to_numeric`.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Numeric {
    Int(i64),
    Float(f64),
    Nan,
}

#[allow(clippy::cast_precision_loss)]
fn number_or_nan(value: &Value) -> f64 {
    match value {
        Value::Float(f) => *f,
        Value::Int(Int::Small(i)) => *i as f64,
        _ => f64::NAN,
    }
}

impl Numeric {
    #[allow(clippy::cast_precision_loss)]
    pub(crate) fn as_float(self) -> f64 {
        match self {
            Self::Int(i) => i as f64,
            Self::Float(f) => f,
            Self::Nan => f64::NAN,
        }
    }
}

/// `maybe_convert_numeric` of one object with `coerce_numeric=True`.
pub(crate) fn numeric_of(value: &Value) -> Numeric {
    match value {
        Value::Bool(b) => Numeric::Int(i64::from(*b)),
        Value::Int(Int::Small(i)) => Numeric::Int(*i),
        Value::Int(Int::Big(big)) => big
            .to_string()
            .parse::<f64>()
            .map_or(Numeric::Nan, Numeric::Float),
        Value::Float(f) if f.is_nan() => Numeric::Nan,
        Value::Float(f) => Numeric::Float(*f),
        Value::Str(s) => parse_numeric(s),
        _ => Numeric::Nan,
    }
}

/// A string of `to_numeric`: an integer literal is an int, a float literal a float,
/// anything else NaN (surrounding white space is ignored).
fn parse_numeric(text: &str) -> Numeric {
    let t = text.trim();
    if t.is_empty() {
        return Numeric::Nan;
    }
    let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
    if !digits.is_empty()
        && digits.bytes().all(|b| b.is_ascii_digit())
        && let Ok(i) = t.parse::<i64>()
    {
        return Numeric::Int(i);
    }
    let lower = t.to_ascii_lowercase();
    let body = lower.strip_prefix(['+', '-']).unwrap_or(&lower);
    let ok = body
        .bytes()
        .all(|b| b.is_ascii_digit() || b == b'.' || b == b'e' || b == b'+' || b == b'-')
        || body == "inf"
        || body == "infinity"
        || body == "nan";
    if !ok {
        return Numeric::Nan;
    }
    match t.parse::<f64>() {
        Ok(f) if f.is_nan() => Numeric::Nan,
        Ok(f) => Numeric::Float(f),
        Err(_) => Numeric::Nan,
    }
}

/// A series with a UTC `DatetimeIndex` (microseconds since the epoch) and a name.
#[derive(Clone, Debug)]
pub struct Series {
    /// `series.name`.
    pub name: Option<String>,
    /// The index in microseconds since 1970-01-01 UTC.
    pub index: Vec<i64>,
    /// The values.
    pub values: Column,
}

impl Series {
    /// Project the raw response to a half-open range deletion before committing it.
    /// Return None if the response would exceed the supplied value limit.
    ///
    /// # Errors
    /// Invalid endpoints or a malformed source column.
    pub fn after_deletion(
        &self,
        start: Option<&DateTime>,
        end: Option<&DateTime>,
        limit: usize,
    ) -> Result<Option<Self>> {
        use crate::timestamp::DbTimestamp;
        let lo = start.map(DbTimestamp::from_datetime).transpose()?;
        let hi = end.map(DbTimestamp::from_datetime).transpose()?;
        let mut index = Vec::new();
        let mut values = Vec::new();
        for (i, &us) in self.index.iter().enumerate() {
            let ts = DbTimestamp::from_instant(us);
            if lo.is_some_and(|s| ts < s) || hi.is_some_and(|e| ts >= e) {
                if index.len() == limit {
                    return Ok(None);
                }
                index.push(us);
                values.push(
                    self.values
                        .get(i)
                        .ok_or_else(|| crate::DataError::runtime("Incomplete raw series"))?,
                );
            }
        }
        Ok(Some(Self::new(
            self.name.clone(),
            index,
            Column::infer(values),
        )))
    }

    /// A series.
    #[must_use]
    pub fn new(name: Option<String>, index: Vec<i64>, values: Column) -> Self {
        Self {
            name,
            index,
            values,
        }
    }

    /// The number of values.
    #[must_use]
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// `series.empty`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// The index as pendulum date-times in UTC (`to_datetime` of each `pd.Timestamp` gives
    /// the same instant).
    ///
    /// # Errors
    ///
    /// `OverflowError` outside the years `datetime` holds.
    pub fn index_datetimes(&self) -> Result<Vec<DateTime>> {
        self.index.iter().map(|us| datetime_utc(*us)).collect()
    }

    /// `series.items()`: the pairs of instant and value.
    #[must_use]
    pub fn items(&self) -> Vec<(i64, Value)> {
        self.index
            .iter()
            .copied()
            .zip(self.values.to_values())
            .collect()
    }
}
