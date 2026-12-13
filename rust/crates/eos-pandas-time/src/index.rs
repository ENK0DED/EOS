//! The data of `DatetimeIndex` and `TimedeltaIndex` (`DatetimeArray`, `TimedeltaArray`):
//! int64 values in one resolution, an optional zone, `NaT` as the int64 minimum, and the
//! element-wise operations as pandas 3.1.1 runs them on arrays (`core/arrays/
//! datetimelike.py`, `datetimes.py`, `timedeltas.py`, the overflow-safe kernels of
//! `tslibs/np_datetime.pyx` and the numpy loops they call).
//!
//! Arrays differ from the scalars in places: overflow is `OverflowError("Overflow in int64
//! addition")`; `Day` adds 24 hours to a naive index and to a `TimedeltaIndex`, but a
//! calendar day to the wall times of an aware index; `DateOffset(n=n, days=d)` adds
//! `n * d` days to the wall times, then localizes them again. The operators themselves
//! (which operand pandas dispatches to, the errors of unsupported pairs) are in
//! [`crate::indexops`].

use std::cmp::Ordering;

use eos_time::datetime::{Date, DateClass};
use eos_time::pyint::{floor_div, modulo};

use crate::dts::Dts;
use crate::error::{PdError, PdResult};
use crate::offsets::Offset;
use crate::timedelta::{PyNum, TdInput, Timedelta};
use crate::timestamp::{
    AmbiguousArg, CmpOp, NonexistentArg, Number, RoundTo, Timestamp, round_nsint64,
};
use crate::unit::{NAT, Reso};
use crate::zone::{
    Ambiguous, Localizer, Nonexistent, TzArg, Zone, maybe_get_tz, tz_convert_from_utc,
    tz_localize_to_utc,
};

/// The values of a field accessor (`.hour`, `.days`, ...): `None` for `NaT`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Field {
    /// The values.
    pub values: Vec<Option<i64>>,
    /// The numpy dtype pandas returns: the integer dtype of the field, `float64` (with NaN)
    /// where a value is `NaT`.
    pub dtype: &'static str,
}

impl Field {
    fn new(values: Vec<Option<i64>>, int_dtype: &'static str) -> Field {
        let dtype = if values.iter().any(Option::is_none) {
            "float64"
        } else {
            int_dtype
        };
        Field { values, dtype }
    }
}

/// The int32 fields of a `DatetimeIndex` ([`DatetimeIndex::field`]).
pub const DATETIME_INT_FIELDS: &[&str] = &[
    "year",
    "month",
    "day",
    "hour",
    "minute",
    "second",
    "microsecond",
    "nanosecond",
    "dayofweek",
    "day_of_week",
    "weekday",
    "dayofyear",
    "day_of_year",
    "quarter",
    "days_in_month",
];

/// The bool fields of a `DatetimeIndex` ([`DatetimeIndex::bool_field`]).
pub const DATETIME_BOOL_FIELDS: &[&str] = &[
    "is_month_start",
    "is_month_end",
    "is_quarter_start",
    "is_quarter_end",
    "is_year_start",
    "is_year_end",
    "is_leap_year",
];

/// The fields of a `TimedeltaIndex` ([`TimedeltaIndex::field`]).
pub const TIMEDELTA_FIELDS: &[&str] = &["days", "seconds", "microseconds", "nanoseconds"];

/// Python's `AttributeError` for a name the class lacks.
fn no_attribute(class: &str, name: &str) -> PdError {
    PdError::new(
        "AttributeError",
        format!("'{class}' object has no attribute '{name}'"),
    )
}

/// A numeric array result: `int64`, or `float64` where pandas masks `NaT` with NaN.
#[derive(Clone, Debug, PartialEq)]
pub enum NumArray {
    /// `int64` values.
    Int64(Vec<i64>),
    /// `float64` values.
    Float64(Vec<f64>),
}

/// The `OverflowError` of `add_overflowsafe` and its cause.
fn addition_overflow(cause: &str) -> PdError {
    PdError::overflow("Overflow in int64 addition").from_cause(PdError::overflow(cause))
}

/// `add_overflowsafe(left, right)`: element-wise sums, `NaT` where an operand is `NaT`; a
/// sum that overflows or lands on the sentinel is an `OverflowError`.
pub(crate) fn add_overflowsafe(left: &[i64], right: impl Fn(usize) -> i64) -> PdResult<Vec<i64>> {
    let mut out = Vec::with_capacity(left.len());
    for (i, &l) in left.iter().enumerate() {
        let r = right(i);
        if l == NAT || r == NAT {
            out.push(NAT);
            continue;
        }
        match l.checked_add(r) {
            Some(NAT) => return Err(addition_overflow("")),
            Some(v) => out.push(v),
            None => return Err(addition_overflow("value too large")),
        }
    }
    Ok(out)
}

/// The error of a name that is no int and no bool field of a `DatetimeIndex`.
fn other_datetime_field(name: &str) -> PdError {
    match name {
        "date" => PdError::value("date is an object field: DatetimeIndex::date"),
        "daysinmonth" | "time" | "timetz" => {
            PdError::not_implemented(format!("DatetimeIndex.{name} is not ported"))
        }
        _ => no_attribute("DatetimeIndex", name),
    }
}

/// numpy's name of a unit in `str(np.timedelta64(v, unit))`.
fn numpy_unit_name(reso: Reso) -> &'static str {
    match reso {
        Reso::S => "seconds",
        Reso::Ms => "milliseconds",
        Reso::Us => "microseconds",
        Reso::Ns => "nanoseconds",
    }
}

/// `astype_overflowsafe(values, M8[to] or m8[to], round_ok)`.
pub(crate) fn astype_overflowsafe(
    values: &[i64],
    from: Reso,
    to: Reso,
    round_ok: bool,
    timedelta: bool,
) -> PdResult<Vec<i64>> {
    let kind = if timedelta {
        "timedelta64"
    } else {
        "datetime64"
    };
    let mut out = Vec::with_capacity(values.len());
    if from == to {
        out.extend_from_slice(values);
    } else if from > to {
        let mult = to.factor_to(from);
        for &v in values {
            if v == NAT {
                out.push(NAT);
                continue;
            }
            if !round_ok && modulo(v, mult) != 0 {
                return Err(PdError::value(format!(
                    "Cannot losslessly cast '{v} {}' to {}",
                    from.abbrev(),
                    to.abbrev()
                )));
            }
            out.push(floor_div(v, mult));
        }
    } else {
        let mult = from.factor_to(to);
        let limit = i64::MAX / mult;
        for &v in values {
            if v == NAT {
                out.push(NAT);
            } else if v > limit || v < -limit {
                return Err(if timedelta {
                    PdError::oob_timedelta(format!(
                        "Cannot convert {v} {} to {kind}[{}] without overflow",
                        numpy_unit_name(from),
                        to.abbrev()
                    ))
                } else {
                    PdError::oob_datetime(format!(
                        "Out of bounds {} timestamp: {}",
                        to.attrname(),
                        Dts::from_value(v, from).iso_string()
                    ))
                });
            } else {
                out.push(v * mult);
            }
        }
    }
    Ok(out)
}

/// numpy's cast of `m8[from]` to the finer `m8[to]`: multiplies and wraps silently,
/// keeping `NaT`.
fn numpy_cast_wrapping(values: &[i64], from: Reso, to: Reso) -> Vec<i64> {
    if from >= to {
        return values.to_vec();
    }
    let mult = from.factor_to(to);
    values
        .iter()
        .map(|&v| if v == NAT { NAT } else { v.wrapping_mul(mult) })
        .collect()
}

/// `algos.is_monotonic(values, timelike=True)`: `(increasing, decreasing)`; `NaT` makes
/// both false.
fn is_monotonic(values: &[i64]) -> (bool, bool) {
    let Some(&first) = values.first() else {
        return (true, true);
    };
    if first == NAT {
        return (false, false);
    }
    let (mut inc, mut dec) = (true, true);
    for pair in values.windows(2) {
        if pair[1] == NAT {
            return (false, false);
        }
        match pair[1].cmp(&pair[0]) {
            Ordering::Less => inc = false,
            Ordering::Greater => dec = false,
            Ordering::Equal => {}
        }
        if !inc && !dec {
            break;
        }
    }
    (inc, dec)
}

/// `len(unique(values)) == len(values)`: `NaT` counts as a value.
fn is_unique(values: &[i64]) -> bool {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    sorted.windows(2).all(|p| p[0] != p[1])
}

/// `nargsort(values, ascending, na_position="last")` with a stable sort of the values that
/// are not `NaT` (numpy's introsort is stable for the short arrays of the cases, see
/// `PORTING.md`).
fn nargsort(values: &[i64], ascending: bool) -> Vec<usize> {
    let mut non_nan: Vec<usize> = (0..values.len()).filter(|&i| values[i] != NAT).collect();
    let nan: Vec<usize> = (0..values.len()).filter(|&i| values[i] == NAT).collect();
    if ascending {
        non_nan.sort_by_key(|&i| values[i]);
    } else {
        non_nan.reverse();
        non_nan.sort_by_key(|&i| values[i]);
        non_nan.reverse();
    }
    non_nan.extend(nan);
    non_nan
}

/// `nargsort(values)` where the values other than `NaT` are distinct.
fn argsort_without_ties(values: &[i64]) -> PdResult<Vec<usize>> {
    let mut seen: Vec<i64> = values.iter().copied().filter(|&v| v != NAT).collect();
    seen.sort_unstable();
    if seen.windows(2).any(|p| p[0] == p[1]) {
        return Err(PdError::not_implemented(
            "argsort of equal values follows numpy's unstable sort, which is not ported",
        ));
    }
    Ok(nargsort(values, true))
}

/// The `ambiguous` of `tz_localize_to_utc` for `n` values.
fn ambiguous_for_array(arg: &AmbiguousArg, n: usize) -> Ambiguous {
    match arg {
        AmbiguousArg::Bool(b) => Ambiguous::Bools(vec![*b; n]),
        AmbiguousArg::List(flags) => Ambiguous::Bools(flags.clone()),
        AmbiguousArg::Str(s) if s == "infer" => Ambiguous::Infer,
        AmbiguousArg::Str(s) if s == "NaT" => Ambiguous::NaT,
        AmbiguousArg::Str(_) => Ambiguous::Raise,
    }
}

/// The check of `DatetimeArray.tz_localize` on `nonexistent`.
fn nonexistent_for_array(arg: &NonexistentArg) -> PdResult<Nonexistent> {
    let text = match arg {
        NonexistentArg::Timedelta(td) => return Ok(Nonexistent::Shift(td.clone())),
        NonexistentArg::Str(text) => text.as_str(),
        NonexistentArg::Other(_) => "",
    };
    Ok(match text {
        "raise" => Nonexistent::Raise,
        "NaT" => Nonexistent::NaT,
        "shift_forward" => Nonexistent::ShiftForward,
        "shift_backward" => Nonexistent::ShiftBackward,
        _ => {
            return Err(PdError::value(
                "The nonexistent argument must be one of 'raise', 'NaT', 'shift_forward', \
                 'shift_backward' or a timedelta object",
            ));
        }
    })
}

/// `Timedelta(days=n).as_unit("s")`: what `Day(n)` adds to an array.
pub(crate) fn day_timedelta(n: i64) -> PdResult<Timedelta> {
    let td = Timedelta::new(
        &TdInput::Kwargs(vec![("days".to_owned(), PyNum::int(n))]),
        None,
    )?
    .ok_or_else(|| PdError::value("Timedelta(days=n) is NaT"))?;
    td.as_unit("s", true)
}

/// The `Timedelta` that `+` and `-` (`negate`) add to a timedelta array and to a naive
/// datetime array: `Timedelta(-tick)` for a `Tick` and `-Timedelta(days=n).as_unit("s")`
/// for `Day(n)`, the offset negated before and the timedelta after the conversion, as
/// `__sub__` does; `None` for `DateOffset`.
fn offset_timedelta(offset: &Offset, negate: bool) -> PdResult<Option<Timedelta>> {
    match offset {
        Offset::Tick(..) if negate => Timedelta::from_offset(&offset.neg()?).map(Some),
        Offset::Tick(..) => Timedelta::from_offset(offset).map(Some),
        Offset::Day(n) if negate => day_timedelta(*n)?.neg().map(Some),
        Offset::Day(n) => day_timedelta(*n).map(Some),
        Offset::DateOffset { .. } => Ok(None),
    }
}

/// The shift of `Day._add_datetime_ndarray`: `n` days in units of `reso`.
///
/// # Errors
///
/// `OverflowError("Overflow in int64 addition")` where the shift leaves `int64` or is
/// the `NaT` sentinel.
fn day_shift(n: i64, reso: Reso) -> PdResult<i64> {
    n.checked_mul(reso.per_day())
        .filter(|&shift| shift != NAT)
        .ok_or_else(|| PdError::overflow("Overflow in int64 addition"))
}

/// The delta of `DateOffset(n=n, days=days)._add_datetime_ndarray` in units of `reso`:
/// `Timedelta(days=days).as_unit("s") * n`, cast to `reso` by `_match_reso`.
///
/// # Errors
///
/// The errors of `Timedelta(days=days)`, of the multiplication and of the cast.
fn date_offset_shift(n: i64, days: i64, reso: Reso) -> PdResult<i64> {
    let delta = day_timedelta(days)?
        .mul(Number::Int(n))?
        .ok_or_else(|| PdError::value("Timedelta * int is NaT"))?;
    Ok(delta.as_reso(reso, true)?.value())
}

/// The comparison of two values of different resolutions, exactly
/// (`compare_mismatched_resolutions`).
fn cmp_mismatched(l: i64, l_reso: Reso, r: i64, r_reso: Reso, op: CmpOp) -> bool {
    if l == NAT || r == NAT {
        return op == CmpOp::Ne;
    }
    let scale = |v: i64, from: Reso| i128::from(v) * i128::from(from.factor_to(Reso::Ns));
    op.holds(scale(l, l_reso).cmp(&scale(r, r_reso)))
}

/// The comparison of two values of one resolution (`NaT` unequal to all).
fn cmp_same(l: i64, r: i64, op: CmpOp) -> bool {
    if l == NAT || r == NAT {
        return op == CmpOp::Ne;
    }
    op.holds(l.cmp(&r))
}

/// The `TypeError` of an ordering comparison between values pandas cannot compare.
pub(crate) fn invalid_comparison(
    op: CmpOp,
    n: usize,
    dtype: &str,
    other: &str,
) -> PdResult<Vec<bool>> {
    match op {
        CmpOp::Eq => Ok(vec![false; n]),
        CmpOp::Ne => Ok(vec![true; n]),
        _ => Err(PdError::type_error(format!(
            "Invalid comparison between dtype={dtype} and {other}"
        ))),
    }
}

// ---------------------------------------------------------------- DatetimeIndex

/// The data of a `DatetimeIndex`: UTC values (wall values when naive) in one resolution.
#[derive(Clone, Debug)]
pub struct DatetimeIndex {
    values: Vec<i64>,
    reso: Reso,
    tz: Option<Zone>,
}

impl DatetimeIndex {
    /// An index of the values (`NaT` as the int64 minimum) in `reso`, aware in `tz`.
    pub fn new(values: Vec<i64>, reso: Reso, tz: Option<Zone>) -> DatetimeIndex {
        DatetimeIndex { values, reso, tz }
    }

    /// An index of the timestamps (`None` for `NaT`) in `reso`, aware in `tz`: each value
    /// converted to `reso` (`astype_overflowsafe`).
    ///
    /// # Errors
    ///
    /// `OutOfBoundsDatetime` or `ValueError` where a value does not fit `reso`.
    pub fn from_timestamps(
        items: &[Option<Timestamp>],
        reso: Reso,
        tz: Option<Zone>,
    ) -> PdResult<DatetimeIndex> {
        let mut values = Vec::with_capacity(items.len());
        for item in items {
            values.push(match item {
                None => NAT,
                Some(ts) => ts.as_reso(reso, true)?.value(),
            });
        }
        Ok(DatetimeIndex { values, reso, tz })
    }

    /// The int64 values (`asi8`).
    pub fn values(&self) -> &[i64] {
        &self.values
    }

    /// The resolution.
    pub fn reso(&self) -> Reso {
        self.reso
    }

    /// `unit`.
    pub fn unit(&self) -> &'static str {
        self.reso.abbrev()
    }

    /// `tz`.
    pub fn tz(&self) -> Option<&Zone> {
        self.tz.as_ref()
    }

    /// `len(index)`.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// `len(index) == 0`.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// `index[i]`: the element as a `Timestamp`, `None` for `NaT` or past the end.
    ///
    /// # Errors
    ///
    /// The errors of the zone.
    pub fn get(&self, i: usize) -> PdResult<Option<Timestamp>> {
        match self.values.get(i) {
            Some(&v) => Timestamp::from_value_and_reso(v, self.reso, self.tz.as_ref()),
            None => Ok(None),
        }
    }

    /// `str(index.dtype)`: `datetime64[ns]` or `datetime64[ns, Europe/Berlin]`.
    ///
    /// # Errors
    ///
    /// The `str()` of a zone that has none.
    pub fn dtype(&self) -> PdResult<String> {
        Ok(match &self.tz {
            None => format!("datetime64[{}]", self.unit()),
            Some(zone) => format!("datetime64[{}, {}]", self.unit(), zone.str()?),
        })
    }

    fn with(&self, values: Vec<i64>) -> DatetimeIndex {
        DatetimeIndex {
            values,
            reso: self.reso,
            tz: self.tz.clone(),
        }
    }

    /// `_local_timestamps()`: the wall values.
    fn local(&self) -> PdResult<Vec<i64>> {
        match &self.tz {
            Some(zone) if !zone.is_utc() => {
                tz_convert_from_utc(&self.values, Some(zone), self.reso)
            }
            _ => Ok(self.values.clone()),
        }
    }

    /// `tz_convert(tz)`.
    ///
    /// # Errors
    ///
    /// `TypeError` for a naive index, the errors of `maybe_get_tz`.
    pub fn tz_convert(&self, tz: &TzArg) -> PdResult<DatetimeIndex> {
        let zone = maybe_get_tz(tz)?;
        if self.tz.is_none() {
            return Err(PdError::type_error(
                "Cannot convert tz-naive timestamps, use tz_localize to localize",
            ));
        }
        Ok(DatetimeIndex {
            values: self.values.clone(),
            reso: self.reso,
            tz: zone,
        })
    }

    /// `tz_localize(tz, ambiguous, nonexistent)`; `tz=None` on an aware index gives the
    /// wall times.
    ///
    /// # Errors
    ///
    /// The `ValueError` of a bad `nonexistent`, `TypeError` for an aware index and a zone,
    /// the errors of `tz_localize_to_utc`.
    pub fn tz_localize(
        &self,
        tz: &TzArg,
        ambiguous: &AmbiguousArg,
        nonexistent: &NonexistentArg,
    ) -> PdResult<DatetimeIndex> {
        let nonexistent = nonexistent_for_array(nonexistent)?;
        if self.tz.is_some() {
            if !matches!(tz, TzArg::None) {
                return Err(PdError::type_error(
                    "Already tz-aware, use tz_convert to convert.",
                ));
            }
            return Ok(DatetimeIndex {
                values: self.local()?,
                reso: self.reso,
                tz: None,
            });
        }
        let zone = maybe_get_tz(tz)?;
        let ambiguous = ambiguous_for_array(ambiguous, self.values.len());
        let values = tz_localize_to_utc(
            &self.values,
            zone.as_ref(),
            &ambiguous,
            &nonexistent,
            self.reso,
        )?;
        Ok(DatetimeIndex {
            values,
            reso: self.reso,
            tz: zone,
        })
    }

    /// `floor`, `ceil` and `round` (`_round`): on the wall times, then localized again.
    ///
    /// # Errors
    ///
    /// The errors of `get_unit_for_round`, `OverflowError("value too large")`, and of
    /// `tz_localize`.
    pub fn round_to(
        &self,
        freq: &Offset,
        mode: RoundTo,
        ambiguous: &AmbiguousArg,
        nonexistent: &NonexistentArg,
    ) -> PdResult<DatetimeIndex> {
        if let Some(zone) = &self.tz {
            let naive = self.tz_localize(&TzArg::None, ambiguous, nonexistent)?;
            let rounded = naive.round_to(freq, mode, ambiguous, nonexistent)?;
            return rounded.tz_localize(&TzArg::Zone(zone.clone()), ambiguous, nonexistent);
        }
        let nanos = crate::offsets::unit_for_round(freq, self.reso)?;
        if nanos == 0 {
            return Ok(self.clone());
        }
        let mut out = Vec::with_capacity(self.values.len());
        for &v in &self.values {
            out.push(round_nsint64(v, mode, nanos)?);
        }
        Ok(self.with(out))
    }

    /// `normalize()`: midnight of the wall day, localized again (`raise`).
    ///
    /// # Errors
    ///
    /// The errors of `tz_localize`.
    pub fn normalize(&self) -> PdResult<DatetimeIndex> {
        let ppd = self.reso.per_day();
        let mut values = Vec::with_capacity(self.values.len());
        // `normalize_i8_timestamps`: each value to its wall time and down to midnight,
        // one at a time, so the first value that fails either step raises.
        if !self.values.is_empty() {
            let info = Localizer::new(self.tz.as_ref(), self.reso)?;
            for &utc in &self.values {
                values.push(if utc == NAT {
                    NAT
                } else {
                    let local = info.utc_to_local(utc)?.0;
                    local.checked_sub(modulo(local, ppd)).ok_or_else(|| {
                        PdError::value("Cannot normalize Timestamp without integer overflow")
                            .from_cause(crate::timestamp::value_too_large())
                    })?
                });
            }
        }
        let naive = DatetimeIndex::new(values, self.reso, None);
        match &self.tz {
            None => Ok(naive),
            Some(zone) => naive.tz_localize(
                &TzArg::Zone(zone.clone()),
                &AmbiguousArg::default(),
                &NonexistentArg::default(),
            ),
        }
    }

    /// `as_unit(unit, round_ok)`.
    ///
    /// # Errors
    ///
    /// `ValueError` for another unit and for a lossy conversion without `round_ok`,
    /// `OutOfBoundsDatetime` for a value that does not fit.
    pub fn as_unit(&self, unit: &str, round_ok: bool) -> PdResult<DatetimeIndex> {
        let Some(reso) = Reso::from_abbrev(unit) else {
            return Err(PdError::value("Supported units are 's', 'ms', 'us', 'ns'"));
        };
        Ok(DatetimeIndex {
            values: astype_overflowsafe(&self.values, self.reso, reso, round_ok, false)?,
            reso,
            tz: self.tz.clone(),
        })
    }

    /// An int32 field of the wall times, one of [`DATETIME_INT_FIELDS`]: `year`, `month`,
    /// `day`, `hour`, `minute`, `second`, `microsecond`, `nanosecond`, `dayofweek`
    /// (`day_of_week`, `weekday`), `dayofyear` (`day_of_year`), `quarter`,
    /// `days_in_month`. The bool fields are [`bool_field`](Self::bool_field).
    ///
    /// # Errors
    ///
    /// `AttributeError("'DatetimeIndex' object has no attribute '{name}'")` for a name
    /// the class lacks, whatever the values; `ValueError` for a bool field and for
    /// `date` ([`date`](Self::date)); `NotImplementedError` for the deprecated
    /// `daysinmonth` and the object arrays `time` and `timetz`; the errors of the zone,
    /// and `ValueError` for a `year` beyond int32.
    pub fn field(&self, name: &str) -> PdResult<Field> {
        if DATETIME_BOOL_FIELDS.contains(&name) {
            return Err(PdError::value(format!(
                "{name} is a bool field: DatetimeIndex::bool_field"
            )));
        }
        if !DATETIME_INT_FIELDS.contains(&name) {
            return Err(other_datetime_field(name));
        }
        let local = self.local()?;
        let mut values = Vec::with_capacity(local.len());
        for &v in &local {
            if v == NAT {
                values.push(None);
                continue;
            }
            let d = Dts::from_value(v, self.reso);
            values.push(Some(match name {
                // `get_date_field` returns int32 and refuses a year beyond it (GH#66549).
                "year" if i32::try_from(d.year).is_err() => {
                    return Err(PdError::value(format!(
                        "year {} is out of range for the int32 result; get the year of the \
                         individual entries with Timestamp.year instead",
                        d.year
                    )));
                }
                "year" => d.year,
                "month" => i64::from(d.month),
                "day" => i64::from(d.day),
                "hour" => i64::from(d.hour),
                "minute" => i64::from(d.min),
                "second" => i64::from(d.sec),
                "microsecond" => i64::from(d.us),
                "nanosecond" => i64::from(d.ps / 1000),
                "quarter" => i64::from((d.month - 1) / 3 + 1),
                "days_in_month" => i64::from(crate::dts::days_in_month(d.year, d.month)),
                "dayofweek" | "weekday" | "day_of_week" => {
                    let days = floor_div(v, self.reso.per_day());
                    modulo(days + 3, 7)
                }
                // `dayofyear` and `day_of_year`, the names checked above.
                _ => {
                    let days = floor_div(v, self.reso.per_day());
                    let jan1 = crate::dts::ymd_to_days(d.year, 1, 1).unwrap_or(days);
                    days - jan1 + 1
                }
            }));
        }
        Ok(Field::new(values, "int32"))
    }

    /// `date`: the `datetime.date` of each wall time (`ints_to_pydatetime(...,
    /// box="date")`), `None` for `NaT`.
    ///
    /// # Errors
    ///
    /// The `ValueError` of `date(year, month, day)` for a year outside 1..9999, the
    /// `OverflowError` of a year beyond a C `int`, and the errors of the zone.
    pub fn date(&self) -> PdResult<Vec<Option<Date>>> {
        let local = self.local()?;
        let mut out = Vec::with_capacity(local.len());
        for &v in &local {
            if v == NAT {
                out.push(None);
                continue;
            }
            let d = Dts::from_value(v, self.reso);
            out.push(Some(
                Date::new(
                    d.year,
                    i64::from(d.month),
                    i64::from(d.day),
                    DateClass::Stdlib,
                )
                .map_err(PdError::from)?,
            ));
        }
        Ok(out)
    }

    /// A bool field of the wall times, one of [`DATETIME_BOOL_FIELDS`]
    /// (`get_start_end_field` without a business frequency, and `is_leap_year`): a numpy
    /// bool array, false for `NaT`.
    ///
    /// # Errors
    ///
    /// `ValueError` for an int field, the errors of [`field`](Self::field) for another
    /// name, whatever the values, and the errors of the zone.
    pub fn bool_field(&self, name: &str) -> PdResult<Vec<bool>> {
        if DATETIME_INT_FIELDS.contains(&name) {
            return Err(PdError::value(format!(
                "{name} is an int field: DatetimeIndex::field"
            )));
        }
        if !DATETIME_BOOL_FIELDS.contains(&name) {
            return Err(other_datetime_field(name));
        }
        let local = self.local()?;
        Ok(local
            .iter()
            .map(|&v| {
                if v == NAT {
                    return false;
                }
                let d = Dts::from_value(v, self.reso);
                let last = d.day == crate::dts::days_in_month(d.year, d.month);
                match name {
                    "is_month_start" => d.day == 1,
                    "is_month_end" => last,
                    "is_quarter_start" => d.day == 1 && d.month % 3 == 1,
                    "is_quarter_end" => last && d.month % 3 == 0,
                    "is_year_start" => d.day == 1 && d.month == 1,
                    "is_year_end" => last && d.month == 12,
                    // `is_leap_year`, the names checked above.
                    _ => crate::dts::is_leapyear(d.year),
                }
            })
            .collect())
    }

    /// `index + Timedelta` (`None`: `NaT`) and `index - Timedelta` (`negate`).
    ///
    /// # Errors
    ///
    /// The errors of the unit conversions, `OverflowError("Overflow in int64 addition")`.
    pub fn add_timedelta(
        &self,
        other: Option<&Timedelta>,
        negate: bool,
    ) -> PdResult<DatetimeIndex> {
        let Some(other) = other else {
            return Ok(self.with(vec![NAT; self.values.len()]));
        };
        let other = if negate { other.neg()? } else { other.clone() };
        let (left, right) = self.match_td(&other)?;
        let values = add_overflowsafe(&left.values, |_| right.value())?;
        Ok(left.with(values))
    }

    fn match_td(&self, other: &Timedelta) -> PdResult<(DatetimeIndex, Timedelta)> {
        Ok(match self.reso.cmp(&other.reso()) {
            Ordering::Less => (self.as_unit(other.reso().abbrev(), true)?, other.clone()),
            Ordering::Greater => (self.clone(), other.as_unit(self.unit(), true)?),
            Ordering::Equal => (self.clone(), other.clone()),
        })
    }

    /// `index + tdi` and `index - tdi` (`negate`).
    ///
    /// # Errors
    ///
    /// `ValueError` for another length, the errors of the unit conversions and of
    /// `add_overflowsafe`.
    pub fn add_timedelta_index(
        &self,
        other: &TimedeltaIndex,
        negate: bool,
    ) -> PdResult<DatetimeIndex> {
        if self.len() != other.len() {
            return Err(PdError::value("cannot add indices of unequal length"));
        }
        let other = if negate { other.neg() } else { other.clone() };
        let (left, right) = match self.reso.cmp(&other.reso) {
            Ordering::Less => (self.as_unit(other.unit(), true)?, other),
            Ordering::Greater => (self.clone(), other.as_unit(self.unit(), true)?),
            Ordering::Equal => (self.clone(), other),
        };
        let values = add_overflowsafe(&left.values, |i| right.values[i])?;
        Ok(left.with(values))
    }

    /// `index + offset` and `index - offset` (`negate`) for `Tick`, `Day` and
    /// `DateOffset(n=..., days=...)`.
    ///
    /// # Errors
    ///
    /// The errors of the conversions, of `add_overflowsafe` and of `tz_localize`;
    /// `OverflowError("Overflow in int64 addition")` for a `Day` on an aware index whose
    /// days leave `int64` in the unit of the index.
    pub fn add_offset(&self, offset: &Offset, negate: bool) -> PdResult<DatetimeIndex> {
        // A `Tick`, and a `Day` on a naive index, add as a `Timedelta`.
        let tick_like = matches!(offset, Offset::Tick(..))
            || (self.tz.is_none() && matches!(offset, Offset::Day(_)));
        if tick_like && let Some(td) = offset_timedelta(offset, negate)? {
            return self.add_timedelta(Some(&td), false);
        }
        // `__sub__` negates the offset before `_add_offset`.
        let offset = if negate {
            offset.neg()?
        } else {
            offset.clone()
        };
        self.add_wall_offset(&offset)
    }

    /// `_add_offset` (`Day` on an aware index and `DateOffset`): the wall times
    /// (`tz_localize(None)`), then `offset._apply_array`, the shift in the unit of the
    /// index added to them, then `tz_localize(tz)`.
    fn add_wall_offset(&self, offset: &Offset) -> PdResult<DatetimeIndex> {
        let wall = self.local()?;
        let delta = match offset {
            Offset::DateOffset { n, days } => date_offset_shift(*n, *days, self.reso)?,
            // `Day` on an aware index.
            other => day_shift(other.n(), self.reso)?,
        };
        let values = add_overflowsafe(&wall, |_| delta)?;
        let result = DatetimeIndex::new(values, self.reso, None);
        match &self.tz {
            None => Ok(result),
            Some(zone) => result.tz_localize(
                &TzArg::Zone(zone.clone()),
                &AmbiguousArg::default(),
                &NonexistentArg::default(),
            ),
        }
    }

    /// `_assert_tzawareness_compat` as `_sub_datetimelike` re-raises it: "compare"
    /// becomes "subtract", raised from the original error.
    fn tzawareness(&self, other_aware: bool) -> PdResult<()> {
        let stop = match (self.tz.is_some(), other_aware) {
            (false, true) => ".",
            (true, false) => "",
            _ => return Ok(()),
        };
        let text =
            |verb: &str| format!("Cannot {verb} tz-naive and tz-aware datetime-like objects{stop}");
        Err(PdError::type_error(text("subtract")).from_cause(PdError::type_error(text("compare"))))
    }

    /// `index - Timestamp` (`None`: `NaT`).
    ///
    /// # Errors
    ///
    /// `TypeError` for a naive and an aware operand, the errors of the conversions and of
    /// `add_overflowsafe`.
    pub fn sub_timestamp(&self, other: Option<&Timestamp>) -> PdResult<TimedeltaIndex> {
        let Some(other) = other else {
            return Ok(TimedeltaIndex::new(vec![NAT; self.len()], self.reso));
        };
        let (left, right) = match self.reso.cmp(&other.reso()) {
            Ordering::Less => (self.as_unit(other.unit(), true)?, other.clone()),
            Ordering::Greater => (self.clone(), other.as_unit(self.unit(), true)?),
            Ordering::Equal => (self.clone(), other.clone()),
        };
        left.tzawareness(right.tz().is_some())?;
        let neg = right.value().wrapping_neg();
        let values = add_overflowsafe(&left.values, |_| neg)?;
        Ok(TimedeltaIndex::new(values, left.reso))
    }

    /// `index - other` for two indexes.
    ///
    /// # Errors
    ///
    /// `ValueError` for another length, `TypeError` for a naive and an aware operand, the
    /// errors of the conversions and of `add_overflowsafe`.
    pub fn sub_index(&self, other: &DatetimeIndex) -> PdResult<TimedeltaIndex> {
        if self.len() != other.len() {
            return Err(PdError::value("cannot add indices of unequal length"));
        }
        let (left, right) = match self.reso.cmp(&other.reso) {
            Ordering::Less => (self.as_unit(other.unit(), true)?, other.clone()),
            Ordering::Greater => (self.clone(), other.as_unit(self.unit(), true)?),
            Ordering::Equal => (self.clone(), other.clone()),
        };
        left.tzawareness(right.tz.is_some())?;
        let values = add_overflowsafe(&left.values, |i| right.values[i].wrapping_neg())?;
        Ok(TimedeltaIndex::new(values, left.reso))
    }

    /// `index <op> Timestamp` (`None`: `NaT`).
    ///
    /// # Errors
    ///
    /// `TypeError` for an ordering comparison of naive and aware values.
    pub fn compare_scalar(&self, other: Option<&Timestamp>, op: CmpOp) -> PdResult<Vec<bool>> {
        let n = self.len();
        let Some(other) = other else {
            return Ok(vec![op == CmpOp::Ne; n]);
        };
        if self.tz.is_some() != other.tz().is_some() {
            return invalid_comparison(op, n, &self.dtype()?, "Timestamp");
        }
        if self.reso != other.reso()
            && let Ok(o) = other.as_unit(self.unit(), false)
        {
            return Ok(self
                .values
                .iter()
                .map(|&v| cmp_same(v, o.value(), op))
                .collect());
        }
        Ok(self
            .values
            .iter()
            .map(|&v| cmp_mismatched(v, self.reso, other.value(), other.reso(), op))
            .collect())
    }

    /// `index <op> other` for two indexes.
    ///
    /// # Errors
    ///
    /// `ValueError` for another length, `TypeError` for an ordering comparison of naive and
    /// aware values.
    pub fn compare_index(&self, other: &DatetimeIndex, op: CmpOp) -> PdResult<Vec<bool>> {
        if self.len() != other.len() {
            return Err(PdError::value("Lengths must match to compare"));
        }
        if self.tz.is_some() != other.tz.is_some() {
            return invalid_comparison(op, self.len(), &self.dtype()?, "DatetimeArray");
        }
        Ok(self
            .values
            .iter()
            .zip(&other.values)
            .map(|(&l, &r)| cmp_mismatched(l, self.reso, r, other.reso, op))
            .collect())
    }

    /// `is_monotonic_increasing`.
    pub fn is_monotonic_increasing(&self) -> bool {
        is_monotonic(&self.values).0
    }

    /// `is_monotonic_decreasing`.
    pub fn is_monotonic_decreasing(&self) -> bool {
        is_monotonic(&self.values).1
    }

    /// `is_unique` (`NaT` counts as a value).
    pub fn is_unique(&self) -> bool {
        is_unique(&self.values)
    }

    /// `has_duplicates`.
    pub fn has_duplicates(&self) -> bool {
        !self.is_unique()
    }

    /// `argsort()`: `NaT` last.
    ///
    /// # Errors
    ///
    /// `NotImplementedError` where two values other than `NaT` are equal: numpy's
    /// `argsort(kind="quicksort")` orders them by its introsort or by the SIMD kernel of
    /// the CPU, which is not ported.
    pub fn argsort(&self) -> PdResult<Vec<usize>> {
        argsort_without_ties(&self.values)
    }

    /// `sort_values(ascending)`: `NaT` last.
    pub fn sort_values(&self, ascending: bool) -> DatetimeIndex {
        let order = nargsort(&self.values, ascending);
        self.with(order.iter().map(|&i| self.values[i]).collect())
    }
}

// ---------------------------------------------------------------- TimedeltaIndex

/// The data of a `TimedeltaIndex`: int64 values in one resolution.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimedeltaIndex {
    values: Vec<i64>,
    reso: Reso,
}

impl TimedeltaIndex {
    /// An index of the values (`NaT` as the int64 minimum) in `reso`.
    pub fn new(values: Vec<i64>, reso: Reso) -> TimedeltaIndex {
        TimedeltaIndex { values, reso }
    }

    /// The int64 values (`asi8`).
    pub fn values(&self) -> &[i64] {
        &self.values
    }

    /// The resolution.
    pub fn reso(&self) -> Reso {
        self.reso
    }

    /// `unit`.
    pub fn unit(&self) -> &'static str {
        self.reso.abbrev()
    }

    /// `len(index)`.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// `len(index) == 0`.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// `str(index.dtype)`: `timedelta64[ns]`.
    pub fn dtype(&self) -> String {
        format!("timedelta64[{}]", self.unit())
    }

    /// `index[i]`: `None` for `NaT` or past the end.
    ///
    /// # Errors
    ///
    /// None in practice (every int64 is a `Timedelta`).
    pub fn get(&self, i: usize) -> PdResult<Option<Timedelta>> {
        match self.values.get(i) {
            Some(&NAT) | None => Ok(None),
            Some(&v) => Timedelta::from_value_and_reso(v, self.reso).map(Some),
        }
    }

    fn with(&self, values: Vec<i64>) -> TimedeltaIndex {
        TimedeltaIndex {
            values,
            reso: self.reso,
        }
    }

    /// `as_unit(unit, round_ok)`.
    ///
    /// # Errors
    ///
    /// `ValueError` for another unit and for a lossy conversion without `round_ok`,
    /// `OutOfBoundsTimedelta` for a value that does not fit.
    pub fn as_unit(&self, unit: &str, round_ok: bool) -> PdResult<TimedeltaIndex> {
        let Some(reso) = Reso::from_abbrev(unit) else {
            return Err(PdError::value("Supported units are 's', 'ms', 'us', 'ns'"));
        };
        Ok(TimedeltaIndex {
            values: astype_overflowsafe(&self.values, self.reso, reso, round_ok, true)?,
            reso,
        })
    }

    /// A field, one of [`TIMEDELTA_FIELDS`]: `days` (int64), `seconds`, `microseconds`,
    /// `nanoseconds` (int32).
    ///
    /// # Errors
    ///
    /// `NotImplementedError` for `components` (a `DataFrame` in pandas), and
    /// `AttributeError("'TimedeltaIndex' object has no attribute '{name}'")` for another
    /// name, whatever the values.
    pub fn field(&self, name: &str) -> PdResult<Field> {
        if name == "components" {
            return Err(PdError::not_implemented(
                "TimedeltaIndex.components is not ported",
            ));
        }
        if !TIMEDELTA_FIELDS.contains(&name) {
            return Err(no_attribute("TimedeltaIndex", name));
        }
        let mut values = Vec::with_capacity(self.values.len());
        for i in 0..self.values.len() {
            values.push(self.get(i)?.map(|td| match name {
                "days" => td.days(),
                "seconds" => td.seconds(),
                "microseconds" => td.microseconds(),
                // `nanoseconds`, the names checked above.
                _ => td.nanoseconds(),
            }));
        }
        Ok(Field::new(
            values,
            if name == "days" { "int64" } else { "int32" },
        ))
    }

    /// `total_seconds()`: NaN for `NaT`. The correction to the true quotient runs only
    /// where some value of the array lies beyond `2**53` (the `NaT` sentinel included).
    pub fn total_seconds(&self) -> Vec<f64> {
        let pps = self.reso.per_second();
        const TWO_53: i64 = 1 << 53;
        let fix = self
            .values
            .iter()
            .any(|&v| !(-TWO_53..=TWO_53).contains(&v));
        self.values
            .iter()
            .map(|&v| {
                if v == NAT {
                    return f64::NAN;
                }
                let floor_s = floor_div(v, pps);
                let residual = modulo(v, pps);
                #[allow(clippy::cast_precision_loss)]
                let floor_f = floor_s as f64;
                #[allow(clippy::cast_precision_loss)]
                let mut result = floor_f + residual as f64 / pps as f64;
                if fix && residual != 0 && floor_s.unsigned_abs() < (1_u64 << 52) {
                    if result == floor_f {
                        result = next_up(result);
                    } else if result == floor_f + 1.0 {
                        result = next_down(result);
                    }
                }
                result
            })
            .collect()
    }

    /// `floor`, `ceil` and `round`.
    ///
    /// # Errors
    ///
    /// The errors of `get_unit_for_round` and `OverflowError("value too large")`.
    pub fn round_to(&self, freq: &Offset, mode: RoundTo) -> PdResult<TimedeltaIndex> {
        let nanos = crate::offsets::unit_for_round(freq, self.reso)?;
        if nanos == 0 {
            return Ok(self.clone());
        }
        let mut out = Vec::with_capacity(self.values.len());
        for &v in &self.values {
            out.push(round_nsint64(v, mode, nanos)?);
        }
        Ok(self.with(out))
    }

    /// `-index` (numpy: wraps, `NaT` stays).
    pub fn neg(&self) -> TimedeltaIndex {
        self.with(self.values.iter().map(|v| v.wrapping_neg()).collect())
    }

    /// `abs(index)` (numpy: wraps, `NaT` stays).
    pub fn abs(&self) -> TimedeltaIndex {
        self.with(self.values.iter().map(|v| v.wrapping_abs()).collect())
    }

    fn match_td(&self, other: &Timedelta) -> PdResult<(TimedeltaIndex, Timedelta)> {
        Ok(match self.reso.cmp(&other.reso()) {
            Ordering::Less => (self.as_unit(other.reso().abbrev(), true)?, other.clone()),
            Ordering::Greater => (self.clone(), other.as_unit(self.unit(), true)?),
            Ordering::Equal => (self.clone(), other.clone()),
        })
    }

    /// `index + Timedelta` (`None`: `NaT`) and `index - Timedelta` (`negate`).
    ///
    /// # Errors
    ///
    /// The errors of the unit conversions and of `add_overflowsafe`.
    pub fn add_timedelta(
        &self,
        other: Option<&Timedelta>,
        negate: bool,
    ) -> PdResult<TimedeltaIndex> {
        let Some(other) = other else {
            return Ok(self.with(vec![NAT; self.values.len()]));
        };
        let other = if negate { other.neg()? } else { other.clone() };
        let (left, right) = self.match_td(&other)?;
        let values = add_overflowsafe(&left.values, |_| right.value())?;
        Ok(left.with(values))
    }

    /// `index + other` and `index - other` (`negate`) for two indexes.
    ///
    /// # Errors
    ///
    /// `ValueError` for another length, the errors of the unit conversions and of
    /// `add_overflowsafe`.
    pub fn add_index(&self, other: &TimedeltaIndex, negate: bool) -> PdResult<TimedeltaIndex> {
        if self.len() != other.len() {
            return Err(PdError::value("cannot add indices of unequal length"));
        }
        let other = if negate { other.neg() } else { other.clone() };
        let (left, right) = match self.reso.cmp(&other.reso) {
            Ordering::Less => (self.as_unit(other.unit(), true)?, other),
            Ordering::Greater => (self.clone(), other.as_unit(self.unit(), true)?),
            Ordering::Equal => (self.clone(), other),
        };
        let values = add_overflowsafe(&left.values, |i| right.values[i])?;
        Ok(left.with(values))
    }

    /// `index + offset` and `index - offset` (`negate`): `Tick` and `Day`.
    ///
    /// # Errors
    ///
    /// `TypeError` for `DateOffset`, the errors of `add_timedelta`.
    pub fn add_offset(&self, offset: &Offset, negate: bool) -> PdResult<TimedeltaIndex> {
        match offset_timedelta(offset, negate)? {
            Some(td) => self.add_timedelta(Some(&td), false),
            None => {
                if negate {
                    offset.neg()?;
                }
                Err(PdError::type_error(
                    "cannot add the type DateOffset to a TimedeltaArray",
                ))
            }
        }
    }

    /// `index + Timestamp`: a `DatetimeIndex` in the zone of the timestamp.
    ///
    /// # Errors
    ///
    /// The errors of the unit conversions and of `add_overflowsafe`.
    pub fn add_timestamp(&self, other: Option<&Timestamp>) -> PdResult<DatetimeIndex> {
        let Some(other) = other else {
            return Ok(DatetimeIndex::new(vec![NAT; self.len()], self.reso, None));
        };
        let (left, right) = match self.reso.cmp(&other.reso()) {
            Ordering::Less => (self.as_unit(other.unit(), true)?, other.clone()),
            Ordering::Greater => (self.clone(), other.as_unit(self.unit(), true)?),
            Ordering::Equal => (self.clone(), other.clone()),
        };
        let values = add_overflowsafe(&left.values, |_| right.value())?;
        Ok(DatetimeIndex::new(values, left.reso, right.tz().cloned()))
    }

    /// `index * number`.
    ///
    /// # Errors
    ///
    /// `OutOfBoundsTimedelta` where a product leaves int64.
    pub fn mul(&self, other: Number) -> PdResult<TimedeltaIndex> {
        if let Number::Float(f) = other
            && f != 0.0
            && f.fract() == 0.0
            && !in_int64(f)
        {
            return Err(PdError::oob_timedelta("Overflow in int64 multiplication"));
        }
        match exact_if_integral(other) {
            Number::Int(k) => {
                let mut out = Vec::with_capacity(self.values.len());
                for &v in &self.values {
                    if v == NAT {
                        out.push(NAT);
                        continue;
                    }
                    match v.checked_mul(k) {
                        Some(NAT) => return Err(mul_overflow("")),
                        Some(p) => out.push(p),
                        None => return Err(mul_overflow("value too large")),
                    }
                }
                Ok(self.with(out))
            }
            Number::Float(f) => {
                let mut out = Vec::with_capacity(self.values.len());
                for &v in &self.values {
                    #[allow(clippy::cast_precision_loss)]
                    let product = (if v == NAT { 0 } else { v }) as f64 * f;
                    if !product.is_nan() && product.abs() >= 9_223_372_036_854_775_808.0 {
                        return Err(PdError::oob_timedelta(
                            "Overflow in timedelta multiplication",
                        ));
                    }
                    out.push(product);
                }
                Ok(self.with(
                    out.iter()
                        .zip(&self.values)
                        .map(|(&p, &v)| {
                            if v == NAT || p.is_nan() {
                                NAT
                            } else {
                                float_to_i64(p)
                            }
                        })
                        .collect(),
                ))
            }
        }
    }

    /// `index / number` (numpy: toward zero, `NaT` for a zero divisor).
    ///
    /// # Errors
    ///
    /// `OutOfBoundsTimedelta` where a quotient leaves int64, `OverflowError("int too big to
    /// convert")` for an integral float divisor beyond int64.
    pub fn div_number(&self, other: Number) -> PdResult<TimedeltaIndex> {
        if let Number::Float(f) = other
            && f != 0.0
            && f.fract() == 0.0
            && !in_int64(f)
        {
            // `_exact_if_integral` gives a Python int, which numpy converts to int64.
            return Err(PdError::overflow("int too big to convert"));
        }
        match exact_if_integral(other) {
            Number::Int(k) => Ok(self.with(
                self.values
                    .iter()
                    .map(|&v| {
                        if v == NAT || k == 0 {
                            NAT
                        } else {
                            v.wrapping_div(k)
                        }
                    })
                    .collect(),
            )),
            Number::Float(f) => {
                if f != 0.0 && !f.is_nan() {
                    for &v in &self.values {
                        #[allow(clippy::cast_precision_loss)]
                        let q = v as f64 / f;
                        if v != NAT && !q.is_nan() && q.abs() >= 9_223_372_036_854_775_808.0 {
                            return Err(PdError::oob_timedelta("Overflow in timedelta division"));
                        }
                    }
                }
                Ok(self.with(
                    self.values
                        .iter()
                        .map(|&v| {
                            if v == NAT {
                                return NAT;
                            }
                            #[allow(clippy::cast_precision_loss)]
                            let q = v as f64 / f;
                            if q.is_nan() || q.is_infinite() {
                                NAT
                            } else {
                                float_to_i64(q)
                            }
                        })
                        .collect(),
                ))
            }
        }
    }

    /// `index // number`: what numpy gives for `m8 // int` (toward zero, `NaT` for zero).
    ///
    /// # Errors
    ///
    /// The errors of [`div_number`](Self::div_number) for a float.
    pub fn floordiv_number(&self, other: Number) -> PdResult<TimedeltaIndex> {
        self.div_number(other)
    }

    fn common(&self, other: &TimedeltaIndex) -> (Vec<i64>, Vec<i64>) {
        let to = self.reso.max(other.reso);
        (
            numpy_cast_wrapping(&self.values, self.reso, to),
            numpy_cast_wrapping(&other.values, other.reso, to),
        )
    }

    /// `index / Timedelta` (`None`: `NaT`): floats, NaN for `NaT`.
    pub fn truediv_timedelta(&self, other: Option<&Timedelta>) -> Vec<f64> {
        let Some(other) = other else {
            return vec![f64::NAN; self.len()];
        };
        let o = TimedeltaIndex::new(vec![other.value(); self.len()], other.reso());
        self.truediv_values(&o)
    }

    fn truediv_values(&self, other: &TimedeltaIndex) -> Vec<f64> {
        let (a, b) = self.common(other);
        a.iter()
            .zip(&b)
            .map(|(&x, &y)| {
                if x == NAT || y == NAT {
                    f64::NAN
                } else {
                    #[allow(clippy::cast_precision_loss)]
                    let q = x as f64 / y as f64;
                    q
                }
            })
            .collect()
    }

    /// `index / other` for two indexes.
    ///
    /// # Errors
    ///
    /// `ValueError` for another length.
    pub fn truediv_index(&self, other: &TimedeltaIndex) -> PdResult<Vec<f64>> {
        if self.len() != other.len() {
            return Err(PdError::value("Cannot divide vectors with unequal lengths"));
        }
        Ok(self.truediv_values(other))
    }

    fn floordiv_values(&self, other: &TimedeltaIndex) -> NumArray {
        let (a, b) = self.common(other);
        let mask: Vec<bool> = self
            .values
            .iter()
            .zip(&other.values)
            .map(|(&x, &y)| x == NAT || y == NAT)
            .collect();
        let ints: Vec<i64> = a
            .iter()
            .zip(&b)
            .map(|(&x, &y)| {
                if x == NAT || y == NAT || y == 0 {
                    0
                } else {
                    floor_div(x, y)
                }
            })
            .collect();
        if mask.iter().any(|&m| m) {
            #[allow(clippy::cast_precision_loss)]
            let floats = ints
                .iter()
                .zip(&mask)
                .map(|(&q, &m)| if m { f64::NAN } else { q as f64 })
                .collect();
            NumArray::Float64(floats)
        } else {
            NumArray::Int64(ints)
        }
    }

    /// `index // Timedelta` (`None`: `NaT`, all NaN).
    pub fn floordiv_timedelta(&self, other: Option<&Timedelta>) -> NumArray {
        let Some(other) = other else {
            return NumArray::Float64(vec![f64::NAN; self.len()]);
        };
        let o = TimedeltaIndex::new(vec![other.value(); self.len()], other.reso());
        self.floordiv_values(&o)
    }

    /// `Timedelta / index`: floats, NaN for `NaT`.
    pub fn rtruediv_timedelta(&self, other: &Timedelta) -> Vec<f64> {
        TimedeltaIndex::new(vec![other.value(); self.len()], other.reso()).truediv_values(self)
    }

    /// `Timedelta // index`.
    pub fn rfloordiv_timedelta(&self, other: &Timedelta) -> NumArray {
        TimedeltaIndex::new(vec![other.value(); self.len()], other.reso()).floordiv_values(self)
    }

    /// `index // other` for two indexes.
    ///
    /// # Errors
    ///
    /// `ValueError` for another length.
    pub fn floordiv_index(&self, other: &TimedeltaIndex) -> PdResult<NumArray> {
        if self.len() != other.len() {
            return Err(PdError::value("Cannot divide vectors with unequal lengths"));
        }
        Ok(self.floordiv_values(other))
    }

    /// `index <op> Timedelta` (`None`: `NaT`).
    pub fn compare_scalar(&self, other: Option<&Timedelta>, op: CmpOp) -> Vec<bool> {
        let Some(other) = other else {
            return vec![op == CmpOp::Ne; self.len()];
        };
        if self.reso != other.reso()
            && let Ok(o) = other.as_unit(self.unit(), false)
        {
            return self
                .values
                .iter()
                .map(|&v| cmp_same(v, o.value(), op))
                .collect();
        }
        self.values
            .iter()
            .map(|&v| cmp_mismatched(v, self.reso, other.value(), other.reso(), op))
            .collect()
    }

    /// `index <op> other` for two indexes.
    ///
    /// # Errors
    ///
    /// `ValueError` for another length.
    pub fn compare_index(&self, other: &TimedeltaIndex, op: CmpOp) -> PdResult<Vec<bool>> {
        if self.len() != other.len() {
            return Err(PdError::value("Lengths must match to compare"));
        }
        Ok(self
            .values
            .iter()
            .zip(&other.values)
            .map(|(&l, &r)| cmp_mismatched(l, self.reso, r, other.reso, op))
            .collect())
    }

    /// `is_monotonic_increasing`.
    pub fn is_monotonic_increasing(&self) -> bool {
        is_monotonic(&self.values).0
    }

    /// `is_monotonic_decreasing`.
    pub fn is_monotonic_decreasing(&self) -> bool {
        is_monotonic(&self.values).1
    }

    /// `is_unique` (`NaT` counts as a value).
    pub fn is_unique(&self) -> bool {
        is_unique(&self.values)
    }

    /// `has_duplicates`.
    pub fn has_duplicates(&self) -> bool {
        !self.is_unique()
    }

    /// `argsort()`: `NaT` last.
    ///
    /// # Errors
    ///
    /// `NotImplementedError` where two values other than `NaT` are equal: numpy's
    /// `argsort(kind="quicksort")` orders them by its introsort or by the SIMD kernel of
    /// the CPU, which is not ported.
    pub fn argsort(&self) -> PdResult<Vec<usize>> {
        argsort_without_ties(&self.values)
    }

    /// `sort_values(ascending)`: `NaT` last.
    pub fn sort_values(&self, ascending: bool) -> TimedeltaIndex {
        let order = nargsort(&self.values, ascending);
        self.with(order.iter().map(|&i| self.values[i]).collect())
    }
}

/// `_exact_if_integral`: a nonzero integral float is an int.
fn exact_if_integral(other: Number) -> Number {
    match other {
        Number::Float(f) if f != 0.0 && f.fract() == 0.0 && in_int64(f) => {
            Number::Int(float_to_i64(f))
        }
        n => n,
    }
}

/// `-2**63 <= f < 2**63`.
fn in_int64(f: f64) -> bool {
    (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&f)
}

/// The `OutOfBoundsTimedelta` of `_mul_int_overflowsafe`, raised from the
/// `OverflowError` of `mul_overflowsafe` and its cause.
fn mul_overflow(cause: &str) -> PdError {
    PdError::oob_timedelta("Overflow in int64 multiplication").from_cause(
        PdError::overflow("Overflow in int64 multiplication").from_cause(PdError::overflow(cause)),
    )
}

/// numpy's cast of a float in the int64 range to int64 (toward zero).
fn float_to_i64(f: f64) -> i64 {
    eos_numeric::py::int(f.trunc()).unwrap_or(NAT)
}

/// `np.nextafter(x, +inf)`.
fn next_up(x: f64) -> f64 {
    if x.is_nan() || x == f64::INFINITY {
        return x;
    }
    if x == 0.0 {
        return f64::from_bits(1);
    }
    let bits = x.to_bits();
    f64::from_bits(if x > 0.0 { bits + 1 } else { bits - 1 })
}

/// `np.nextafter(x, -inf)`.
fn next_down(x: f64) -> f64 {
    -next_up(-x)
}
