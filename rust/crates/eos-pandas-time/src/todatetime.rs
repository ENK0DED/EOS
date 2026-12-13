//! `pd.to_datetime` of pandas 3.1.1 (`core/tools/datetimes.py`) for the inputs EOS passes:
//! scalars, lists, numpy arrays, `Index` and `Series` of strings, numbers, `datetime`
//! objects and `Timestamp`s, and of `datetime64` values, with `utc`, `format=None` (the
//! guessed format), `"mixed"`, `"ISO8601"`, an explicit ISO 8601 format, `unit` and
//! `errors`.
//!
//! The paths are pandas': `tslib.array_to_datetime` for `format="mixed"` and where no
//! format is guessed, `strptime.array_strptime` with the format-checking ISO parser of
//! `np_datetime_strings.c` for an ISO 8601 format and the regex of `TimeRE`
//! (`strptime.rs`) for the strings it refuses and every other format,
//! `_to_datetime_with_unit` for `unit=`; above 50 repeating objects the cache of unique
//! values (`cache.rs`). The strings `"now"` and `"today"` read the clock of the `eos-time`
//! context.
//! `array_to_datetime_with_tz` serves `pd.DatetimeIndex(list, tz=...)` (`construct.rs`).

use eos_time::datetime::{Date, Naive};
use eos_time::dateutil;
use eos_time::pyint::BigInt;
use eos_time::pystr;
use eos_time::timedelta::TimeDelta;
use eos_time::tz;
use regex::Regex;

use crate::cache::{Container, convert_cached};
use crate::dts::{Dts, days_in_month, is_leapyear};
use crate::error::{PdError, PdResult};
use crate::index::DatetimeIndex;
use crate::parse::{IsoParsed, dateutil_parse_for_guess, parse_iso_8601};
use crate::strptime::{self, ParsedTz};
use crate::timedelta::is_nat_string;
use crate::timestamp::{
    DtFields, Number, PyDateTime, Timestamp, TsInput, TsObject, cast_from_unit, check_nat_sentinel,
    convert_datetime_to_tsobject, convert_to_tsobject_out, precision_from_unit,
};
use crate::unit::{NAT, NpyUnit, Reso, convert_reso};
use crate::warn;
use crate::zone::{
    Ambiguous, Nonexistent, TzArg, Zone, py_int, tz_compare, tz_localize_to_utc_single,
};

/// An element of an object array (what `to_datetime` reads one by one).
#[derive(Clone, Debug)]
pub enum Element {
    /// `None`.
    None,
    /// `pd.NaT`.
    NaT,
    /// A `bool`.
    Bool(bool),
    /// An `int` within int64.
    Int(i64),
    /// An `int` beyond int64 (one within it is read as the [`Element::Int`] of it).
    BigInt(BigInt),
    /// A `float` (NaN included).
    Float(f64),
    /// A `str`.
    Str(String),
    /// A `datetime.datetime` (pendulum's `DateTime` included).
    DateTime(PyDateTime),
    /// A `datetime.date`.
    Date(Date),
    /// A `Timestamp`.
    Timestamp(Timestamp),
}

/// The values of an array, an `Index` or a `Series` by dtype.
#[derive(Clone, Debug)]
pub enum Values {
    /// `object`.
    Objects(Vec<Element>),
    /// `int64`.
    Ints(Vec<i64>),
    /// `uint64`.
    UInts(Vec<u64>),
    /// `float64`.
    Floats(Vec<f64>),
    /// `bool`.
    Bools(Vec<bool>),
    /// `datetime64[unit]` or `datetime64[unit, tz]` (a supported unit).
    Datetimes(DatetimeIndex),
}

/// What `pd.to_datetime` is given.
#[derive(Clone, Debug)]
pub enum Input {
    /// A scalar.
    Scalar(Element),
    /// A `list` or `tuple` (made an object array).
    List(Vec<Element>),
    /// A numpy array.
    Array(Values),
    /// An `Index`.
    Index(Values),
    /// A `Series` (its index comes back unchanged).
    Series(Values),
}

/// The keyword arguments of `pd.to_datetime` that EOS passes.
#[derive(Clone, Debug)]
pub struct Options {
    /// `errors` (`"raise"` or `"coerce"`).
    pub errors: String,
    /// `utc`.
    pub utc: bool,
    /// `format`.
    pub format: Option<String>,
    /// `exact` (`None`: not given).
    pub exact: Option<bool>,
    /// `unit`.
    pub unit: Option<String>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            errors: "raise".to_owned(),
            utc: false,
            format: None,
            exact: None,
            unit: None,
        }
    }
}

/// What `pd.to_datetime` returns.
#[derive(Clone, Debug)]
pub enum Output {
    /// A `Timestamp`, `None` for `NaT`.
    Scalar(Option<Timestamp>),
    /// A `DatetimeIndex` (for an array, a list and an `Index`).
    Index(DatetimeIndex),
    /// The values of a `Series` with the index of the input.
    Series(DatetimeIndex),
}

fn not_ported(what: &str) -> PdError {
    PdError::not_implemented(format!("to_datetime of {what} is not ported"))
}

/// `pd.to_datetime(arg, errors=..., utc=..., format=..., exact=..., unit=...)`.
///
/// # Errors
///
/// What pandas raises; `NotImplementedError` for the forms named in the module.
pub fn to_datetime(input: &Input, opts: &Options) -> PdResult<Output> {
    if opts.errors != "raise" && opts.errors != "coerce" {
        return Err(PdError::value(
            "errors must be one of 'raise', or 'coerce'.",
        ));
    }
    if opts.exact.is_some() && matches!(opts.format.as_deref(), Some("mixed" | "ISO8601")) {
        return Err(PdError::value(
            "Cannot use 'exact' when 'format' is 'mixed' or 'ISO8601'",
        ));
    }
    match input {
        Input::Scalar(Element::None) => Ok(Output::Scalar(None)),
        Input::Scalar(Element::Timestamp(ts)) => {
            if !opts.utc {
                return Ok(Output::Scalar(Some(ts.clone())));
            }
            let utc = TzArg::Str("utc".to_owned());
            let out = if ts.tz().is_some() {
                ts.tz_convert(&utc)?
            } else {
                ts.tz_localize(&utc, &Default::default(), &Default::default())?
            };
            Ok(Output::Scalar(out))
        }
        Input::Scalar(element) => {
            // `np.array([arg])`: a str, datetime or date makes an object array, as does an
            // int beyond uint64 or below int64.
            let values = match element {
                Element::Int(i) => Values::Ints(vec![*i]),
                Element::BigInt(b) => match (b.to_i64(), b.to_i128().map(u64::try_from)) {
                    (Some(i), _) => Values::Ints(vec![i]),
                    (None, Some(Ok(u))) => Values::UInts(vec![u]),
                    _ => Values::Objects(vec![element.clone()]),
                },
                Element::Float(f) => Values::Floats(vec![*f]),
                Element::Bool(b) => Values::Bools(vec![*b]),
                other => Values::Objects(vec![other.clone()]),
            };
            let index = convert_listlike(&values, opts)?;
            Ok(Output::Scalar(index.get(0)?))
        }
        Input::List(elements) => {
            if let Some(index) = convert_cached(Container::List, elements, opts)? {
                return Ok(Output::Index(index));
            }
            Ok(Output::Index(convert_listlike(
                &Values::Objects(elements.clone()),
                opts,
            )?))
        }
        Input::Array(values) | Input::Index(values) => {
            let container = if matches!(input, Input::Array(_)) {
                Container::Array
            } else {
                Container::Index
            };
            if let Values::Objects(elements) = values
                && let Some(index) = convert_cached(container, elements, opts)?
            {
                return Ok(Output::Index(index));
            }
            Ok(Output::Index(convert_listlike(values, opts)?))
        }
        Input::Series(values) => {
            if let Values::Objects(elements) = values
                && let Some(index) = convert_cached(Container::Series, elements, opts)?
            {
                return Ok(Output::Series(index));
            }
            Ok(Output::Series(convert_listlike(values, opts)?))
        }
    }
}

/// `_convert_listlike_datetimes(arg, format, utc=..., unit=..., errors=..., exact=...)`.
pub(crate) fn convert_listlike(values: &Values, opts: &Options) -> PdResult<DatetimeIndex> {
    let coerce = opts.errors == "coerce";
    match values {
        Values::Datetimes(index) => {
            if opts.utc {
                return Ok(DatetimeIndex::new(
                    index.values().to_vec(),
                    index.reso(),
                    Some(Zone::utc()),
                ));
            }
            Ok(index.clone())
        }
        _ if opts.unit.is_some() => {
            if opts.format.is_some() {
                return Err(PdError::value("cannot specify both format and unit"));
            }
            with_unit(values, opts.unit.as_deref().unwrap_or("ns"), opts)
        }
        Values::Bools(b) => {
            if coerce {
                return Ok(DatetimeIndex::new(vec![NAT; b.len()], Reso::Ns, None));
            }
            Err(PdError::type_error(
                "dtype bool cannot be converted to datetime64[ns]",
            ))
        }
        Values::Floats(f) => {
            // `maybe_convert_dtype`: `astype("M8[ns]").view("i8")`, numpy's cast: `NaN` is
            // `NaT`, a float is truncated, and one beyond int64 (infinities included)
            // gives the int64 minimum, `NaT`, as x86-64's `cvttsd2si` does, with one
            // `RuntimeWarning` for the cast.
            let mut ints = Vec::with_capacity(f.len());
            let mut invalid = false;
            for &x in f {
                if x.is_nan() {
                    ints.push(Element::Int(NAT));
                } else if (-9.223_372_036_854_776e18..9.223_372_036_854_776e18).contains(&x) {
                    ints.push(Element::Int(eos_numeric::py::int(x.trunc()).unwrap_or(NAT)));
                } else {
                    invalid = true;
                    ints.push(Element::Int(NAT));
                }
            }
            if invalid {
                warn::warn("RuntimeWarning", "invalid value encountered in cast");
            }
            objects(&ints, opts)
        }
        Values::Ints(i) => objects(
            &i.iter().map(|&v| Element::Int(v)).collect::<Vec<_>>(),
            opts,
        ),
        // `ensure_object`: Python ints.
        Values::UInts(u) => objects(&uint_elements(u), opts),
        Values::Objects(e) => objects(e, opts),
    }
}

/// The Python ints of uint64 values.
fn uint_elements(values: &[u64]) -> Vec<Element> {
    values
        .iter()
        .map(|&u| {
            i64::try_from(u).map_or_else(
                |_| Element::BigInt(BigInt::from_i128(i128::from(u))),
                Element::Int,
            )
        })
        .collect()
}

/// The object path of `_convert_listlike_datetimes`: the format, then `array_strptime`
/// or `objects_to_datetime64`.
fn objects(elements: &[Element], opts: &Options) -> PdResult<DatetimeIndex> {
    let format = match &opts.format {
        Some(f) => Some(f.clone()),
        None => guess_format_for_array(elements)?,
    };
    match format.as_deref() {
        Some(fmt) if fmt != "mixed" => {
            let exact = opts.exact.unwrap_or(true);
            let (values, reso, tz) =
                array_strptime(elements, fmt, exact, &opts.errors, opts.utc, None)?;
            let tz = if opts.utc { Some(Zone::utc()) } else { tz };
            Ok(DatetimeIndex::new(values, reso, tz))
        }
        _ => {
            let (values, reso, tz) =
                array_to_datetime(elements, &opts.errors, opts.utc, None, None)?;
            let tz = match tz {
                Some(z) => Some(z),
                None if opts.utc => Some(Zone::utc()),
                None => None,
            };
            Ok(DatetimeIndex::new(values, reso, tz))
        }
    }
}

// ---------------------------------------------------------------- unit=

/// `get_default_reso(unit)`: microseconds or nanoseconds.
fn default_reso(unit: NpyUnit) -> Reso {
    if unit >= NpyUnit::Nano {
        Reso::Ns
    } else {
        Reso::Us
    }
}

/// The supported unit of a numpy unit at least as fine, for `astype(M8[unit])`.
fn npy_unit(unit: &str) -> PdResult<NpyUnit> {
    let npy = NpyUnit::from_abbrev(Some(unit))?;
    if npy == NpyUnit::Generic {
        return Err(not_ported("unit=None"));
    }
    Ok(npy)
}

/// `_to_datetime_with_unit(arg, unit, name, utc, errors)`.
fn with_unit(values: &Values, unit: &str, opts: &Options) -> PdResult<DatetimeIndex> {
    let coerce = opts.errors == "coerce";
    let finish = |values: Vec<i64>, reso: Reso, tz: Option<Zone>| -> DatetimeIndex {
        let tz = match tz {
            Some(z) => Some(z),
            None if opts.utc => Some(Zone::utc()),
            None => None,
        };
        DatetimeIndex::new(values, reso, tz)
    };
    match values {
        Values::Ints(ints) => match ints_with_unit(ints, unit) {
            Ok((v, r)) => Ok(finish(v, r, None)),
            Err(e) if coerce && e.class == "OutOfBoundsDatetime" => {
                let elements: Vec<Element> = ints.iter().map(|&i| Element::Int(i)).collect();
                let (v, r, tz) =
                    array_to_datetime(&elements, &opts.errors, opts.utc, None, Some(unit))?;
                Ok(finish(v, r, tz))
            }
            Err(e) => Err(e),
        },
        Values::Floats(floats) => {
            let lo = -9.223_372_036_854_776e18;
            let hi = 9.223_372_036_854_776e18;
            let integral = floats
                .iter()
                .all(|&x| x.is_nan() || ((lo..hi).contains(&x) && x.trunc() == x));
            if integral {
                let ints: Vec<i64> = floats
                    .iter()
                    .map(|&x| {
                        if x.is_nan() {
                            0
                        } else {
                            eos_numeric::py::int(x).unwrap_or(NAT)
                        }
                    })
                    .collect();
                let mut index = with_unit(&Values::Ints(ints), unit, opts)?;
                let mut values = index.values().to_vec();
                for (v, x) in values.iter_mut().zip(floats) {
                    if x.is_nan() {
                        *v = NAT;
                    }
                }
                index = DatetimeIndex::new(values, index.reso(), index.tz().cloned());
                return Ok(index);
            }
            match cast_from_unit_vectorized(floats, unit) {
                Ok(v) => Ok(finish(v, Reso::Ns, None)),
                Err(e) if e.class == "OutOfBoundsDatetime" => {
                    if coerce {
                        let elements: Vec<Element> =
                            floats.iter().map(|&f| Element::Float(f)).collect();
                        let (v, r, tz) =
                            array_to_datetime(&elements, &opts.errors, opts.utc, None, Some(unit))?;
                        return Ok(finish(v, r, tz));
                    }
                    Err(
                        PdError::oob_datetime(format!("cannot convert input with unit '{unit}'"))
                            .from_cause(e),
                    )
                }
                Err(e) => Err(e),
            }
        }
        Values::UInts(uints) => {
            // A value beyond int64 raises, or with errors coerced makes the values objects;
            // the others are cast as int64 values are.
            if uints.iter().any(|&u| i64::try_from(u).is_err()) {
                if opts.errors == "raise" {
                    return Err(PdError::oob_datetime(format!(
                        "cannot convert input with unit '{unit}'"
                    )));
                }
                return with_unit(&Values::Objects(uint_elements(uints)), unit, opts);
            }
            let ints = uints.iter().map(|&u| u.cast_signed()).collect();
            with_unit(&Values::Ints(ints), unit, opts)
        }
        Values::Bools(bools) => {
            let elements: Vec<Element> = bools.iter().map(|&b| Element::Bool(b)).collect();
            let (v, r, tz) =
                array_to_datetime(&elements, &opts.errors, opts.utc, None, Some(unit))?;
            Ok(finish(v, r, tz))
        }
        Values::Objects(elements) => {
            let (v, r, tz) = array_to_datetime(elements, &opts.errors, opts.utc, None, Some(unit))?;
            // `DatetimeIndex(arr).tz_localize("UTC").tz_convert(tz_parsed)`.
            Ok(finish(v, r, tz))
        }
        Values::Datetimes(_) => Err(not_ported("datetime64 values with unit=")),
    }
}

/// The int64 branch of `_to_datetime_with_unit`: `astype(f"datetime64[{unit}]")`, then
/// for units other than `us` and `ns` `astype_overflowsafe` to the default unit
/// (`get_default_reso`: microseconds, nanoseconds for the units finer than them).
fn ints_with_unit(ints: &[i64], unit: &str) -> PdResult<(Vec<i64>, Reso)> {
    crate::unit::dtype_unit("datetime64", unit)?;
    if let Some(reso) = Reso::from_abbrev(unit).filter(|r| matches!(r, Reso::Us | Reso::Ns)) {
        return Ok((ints.to_vec(), reso));
    }
    let npy = npy_unit(unit)?;
    let out = default_reso(npy);
    let values = npy_astype_overflowsafe(ints, npy, out)?;
    Ok((values, out))
}

/// `pandas_datetime_to_datetimestruct(value, unit)`, the week multiplied by 7 with
/// int64's wrapping as in C.
fn npy_dts(value: i64, unit: NpyUnit) -> Dts {
    let from_days = |days: i64, hour: i64, min: i64| {
        let (year, month, day) = crate::dts::days_to_ymd(days);
        // `hour` and `min` are remainders below 24 and 60.
        let field = |v: i64| i32::try_from(v).unwrap_or(0);
        Dts::new(year, month, day, field(hour), field(min), 0, 0)
    };
    match unit {
        NpyUnit::Year => Dts::new(1970_i64.wrapping_add(value), 1, 1, 0, 0, 0, 0),
        NpyUnit::Month => {
            let (years, month) = crate::unit::floor_divmod(value, 12);
            let month = i32::try_from(month).unwrap_or(0) + 1;
            Dts::new(1970_i64.wrapping_add(years), month, 1, 0, 0, 0, 0)
        }
        NpyUnit::Week => from_days(value.wrapping_mul(7), 0, 0),
        NpyUnit::Day => from_days(value, 0, 0),
        NpyUnit::Hour => {
            let (days, hour) = crate::unit::floor_divmod(value, 24);
            from_days(days, hour, 0)
        }
        NpyUnit::Minute => {
            let (days, rest) = crate::unit::floor_divmod(value, 1440);
            from_days(days, rest / 60, rest % 60)
        }
        NpyUnit::Second => Dts::from_value(value, Reso::S),
        NpyUnit::Milli => Dts::from_value(value, Reso::Ms),
        NpyUnit::Micro => Dts::from_value(value, Reso::Us),
        _ => Dts::from_value(value, Reso::Ns),
    }
}

/// `astype_overflowsafe(values.astype(f"M8[{from}]"), M8[to])`: floor division to a
/// coarser unit; years and months through the date and its bounds
/// (`_astype_overflowsafe_to_larger_unit_via_dts`); the other units multiplied, the
/// values beyond `int64` refused with the date of the value.
///
/// # Errors
///
/// `OutOfBoundsDatetime("Out of bounds {attrname} timestamp: {date}")`.
fn npy_astype_overflowsafe(values: &[i64], from: NpyUnit, to: Reso) -> PdResult<Vec<i64>> {
    let to_npy = to.npy();
    if from == to_npy {
        return Ok(values.to_vec());
    }
    let keep_nat = |f: &dyn Fn(i64) -> PdResult<i64>| -> PdResult<Vec<i64>> {
        values
            .iter()
            .map(|&v| if v == NAT { Ok(NAT) } else { f(v) })
            .collect()
    };
    if from > to_npy {
        let mult = crate::timestamp::conversion_factor(to_npy, from)?;
        return keep_nat(&|v| Ok(crate::unit::floor_divmod(v, mult).0));
    }
    if matches!(from, NpyUnit::Year | NpyUnit::Month) {
        return keep_nat(&|v| {
            let dts = npy_dts(v, from);
            dts.check_bounds(to)?;
            dts.to_value(to)
        });
    }
    let mult = crate::timestamp::conversion_factor(from, to_npy)?;
    let limit = i64::MAX / mult;
    keep_nat(&|v| {
        if v > limit || v < -limit {
            return Err(PdError::oob_datetime(format!(
                "Out of bounds {} timestamp: {}",
                to.attrname(),
                npy_dts(v, from).iso_string()
            )));
        }
        Ok(v * mult)
    })
}

/// `cast_from_unit_vectorized(values, unit)` (to nanoseconds).
fn cast_from_unit_vectorized(values: &[f64], unit: &str) -> PdResult<Vec<i64>> {
    let nat_f = -9.223_372_036_854_776e18;
    let bound = 9.223_372_036_854_776e18;
    // `_raise_if_outside_int64`.
    let outside = || -> PdResult<()> {
        for &x in values {
            if !x.is_nan() && x != nat_f && (x >= bound || x < nat_f) {
                return Err(PdError::oob_datetime(format!(
                    "cannot convert input {} with the unit '{unit}'",
                    eos_numeric::pyfmt::float_repr(x)
                )));
            }
        }
        Ok(())
    };
    if matches!(unit, "Y" | "M") {
        if !values.iter().all(|x| !x.is_finite() || x.fract() == 0.0) {
            return Err(PdError::value(format!(
                "Conversion of non-round float with unit={unit} is ambiguous"
            )));
        }
        outside()?;
        // `values.astype(f"M8[{unit}]")`: NaN is `NaT`, the rest within int64.
        let ints: Vec<i64> = values
            .iter()
            .map(|&x| eos_numeric::py::int(x).unwrap_or(NAT))
            .collect();
        return npy_astype_overflowsafe(&ints, npy_unit(unit)?, Reso::Ns);
    }
    let npy = npy_unit(unit)?;
    let (m, p) = precision_from_unit(npy, NpyUnit::Nano)?;
    outside()?;
    let mut out = Vec::with_capacity(values.len());
    let mut estimates = Vec::with_capacity(values.len());
    #[allow(clippy::cast_precision_loss)]
    let m_f = m as f64;
    for &x in values {
        let safe = if x.is_nan() { 0.0 } else { x };
        let mut base = eos_numeric::py::int(safe.trunc()).unwrap_or(NAT);
        #[allow(clippy::cast_precision_loss)]
        let mut frac = safe - base as f64;
        let nat = x.is_nan() || safe == nat_f;
        if nat {
            base = 0;
        }
        if p != 0 {
            frac = np_round(frac, p);
        }
        let frac_part = (frac * m_f).trunc();
        let frac_int = eos_numeric::py::int(frac_part).unwrap_or(NAT);
        let value = base.wrapping_mul(m).wrapping_add(frac_int);
        #[allow(clippy::cast_precision_loss)]
        estimates.push((base as f64) * m_f + frac * m_f);
        out.push(if nat { NAT } else { value });
    }
    if m != 1 {
        let near = 9.223_372_036_854_776e18 * (1.0 - 1.0 / 1_073_741_824.0);
        if estimates.iter().any(|&r| r >= near || r <= -near) {
            for (i, (&r, &v)) in estimates.iter().zip(&out).enumerate() {
                let nat = values[i].is_nan() || values[i] == nat_f;
                #[allow(clippy::cast_precision_loss)]
                if !nat && (r - v as f64).abs() >= 9.223_372_036_854_776e18 {
                    return Err(PdError::oob_datetime(format!(
                        "cannot convert input {} with the unit '{unit}'",
                        eos_numeric::pyfmt::float_repr(values[i])
                    )));
                }
            }
        }
    }
    Ok(out)
}

/// `np.round(x, decimals)`: `rint(x * 10**d) / 10**d`.
fn np_round(x: f64, decimals: i32) -> f64 {
    let mut f = 1.0;
    for _ in 0..decimals {
        f *= 10.0;
    }
    (x * f).round_ties_even() / f
}

// ---------------------------------------------------------------- parse state

/// A member of `out_tzoffset_vals`.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Offset {
    Naive,
    Seconds(i64),
}

/// `DatetimeParseState`.
#[derive(Debug, Default)]
struct ParseState {
    found_tz: bool,
    found_naive: bool,
    found_naive_str: bool,
    found_aware_str: bool,
    found_other: bool,
    offsets: Vec<Offset>,
    creso: Option<Reso>,
    creso_ever_changed: bool,
}

impl ParseState {
    fn new(creso: Option<Reso>) -> Self {
        ParseState {
            creso,
            ..ParseState::default()
        }
    }

    fn add_offset(&mut self, offset: Offset) {
        if !self.offsets.contains(&offset) {
            self.offsets.push(offset);
        }
    }

    fn update_creso(&mut self, item: Reso) {
        match self.creso {
            None => self.creso = Some(item),
            Some(c) if item > c => {
                self.creso = Some(item);
                self.creso_ever_changed = true;
            }
            Some(_) => {}
        }
    }

    fn process_datetime(
        &mut self,
        tz: Option<&Zone>,
        tz_out: Option<Zone>,
        utc: bool,
    ) -> PdResult<Option<Zone>> {
        if tz.is_some() {
            self.found_tz = true;
        } else {
            self.found_naive = true;
        }
        let mixed = || {
            PdError::value(
                "Tz-aware datetime.datetime cannot be converted to datetime64 unless utc=True",
            )
        };
        match tz {
            Some(zone) => {
                if utc {
                    Ok(tz_out)
                } else if self.found_naive
                    || tz_out
                        .as_ref()
                        .is_some_and(|t| !tz_compare(Some(t), Some(zone)))
                {
                    Err(mixed())
                } else {
                    Ok(Some(zone.clone()))
                }
            }
            None => {
                if self.found_tz && !utc {
                    return Err(PdError::value("Cannot mix tz-aware with tz-naive values"));
                }
                Ok(tz_out)
            }
        }
    }

    fn check_for_mixed_inputs(
        &mut self,
        tz_out: Option<Zone>,
        utc: bool,
    ) -> PdResult<Option<Zone>> {
        let mixed = || {
            PdError::value(
                "Mixed timezones detected. Pass utc=True in to_datetime or tz='UTC' in \
                 DatetimeIndex to convert to a common timezone.",
            )
        };
        if self.found_aware_str && !utc {
            let same = self.offsets.len() == 1;
            if !same || self.found_naive || self.found_other {
                return Err(mixed());
            }
            let Some(Offset::Seconds(seconds)) = self.offsets.first().copied() else {
                return Err(mixed());
            };
            let tz2 = fixed_zone(seconds)?;
            if let Some(t) = &tz_out {
                if !tz_compare(Some(t), Some(&tz2)) {
                    return Err(mixed());
                }
                return Ok(tz_out);
            }
            return Ok(Some(tz2));
        }
        if !utc && tz_out.is_some() && (self.found_other || self.found_naive_str) {
            return Err(mixed());
        }
        Ok(tz_out)
    }
}

/// `timezone(timedelta(seconds=s))`: `timezone.utc` for zero.
fn fixed_zone(seconds: i64) -> PdResult<Zone> {
    if seconds == 0 {
        return Ok(Zone::utc());
    }
    let td = TimeDelta::from_whole_seconds(seconds)?;
    if seconds.abs() >= 86_400 {
        return Err(PdError::value(format!(
            "offset must be a timedelta strictly between -timedelta(hours=24) and \
             timedelta(hours=24), not {}.",
            td.repr()
        )));
    }
    Ok(Zone::Py(tz::std_timezone(td, None)))
}

/// `tz.utcoffset(None).total_seconds()` of a fixed offset.
fn offset_seconds(zone: &Zone) -> PdResult<i64> {
    let naive = Naive::new(1970, 1, 1, 0, 0, 0, 0)?;
    let td = zone.utcoffset(&naive, 0)?;
    Ok(i64::try_from(td.total_microseconds() / 1_000_000).unwrap_or(0))
}

/// `except (TypeError, OverflowError, ValueError)`.
fn caught(e: &PdError) -> bool {
    e.is_value_error() || e.is_overflow_error() || e.class == "TypeError"
}

/// `checknull_with_nat_and_na(val)`.
fn is_null(e: &Element) -> bool {
    matches!(e, Element::None | Element::NaT) || matches!(e, Element::Float(f) if f.is_nan())
}

/// `parse_today_now(val, &iresult, utc, creso, infer_reso)`: the value of `"now"`
/// (`Timestamp.now(timezone.utc)` with `utc`, else `Timestamp.now()`) and of `"today"`
/// (`Timestamp.today()`, the local wall time also with `utc`) in `creso`, microseconds
/// where the resolution is inferred; `None` for another string. Each call reads the
/// clock of the `eos-time` context once.
fn parse_today_now(text: &str, utc: bool, creso: Reso, infer: bool) -> PdResult<Option<i64>> {
    let tz = match text {
        "now" if utc => TzArg::Zone(Zone::utc()),
        "now" | "today" => TzArg::None,
        _ => return Ok(None),
    };
    let target = if infer { Reso::Us } else { creso };
    Ok(Some(match Timestamp::now(&tz)? {
        Some(ts) => ts.as_unit(target.abbrev(), true)?.value(),
        None => NAT,
    }))
}

/// `parse_pydatetime(val, &dts, creso)` for a `datetime` or a `Timestamp`.
fn parse_pydatetime(
    fields: &DtFields,
    ts: Option<&Timestamp>,
    text: &dyn Fn() -> String,
    creso: Reso,
) -> PdResult<i64> {
    if fields.tz.is_some() {
        return Ok(convert_datetime_to_tsobject(fields, None, 0, creso)?.value);
    }
    if let Some(ts) = ts {
        return Ok(ts.as_unit(creso.abbrev(), true)?.value());
    }
    fields.dts.to_value(creso).map_err(|err| {
        PdError::oob_datetime(format!(
            "Out of bounds {} timestamp: {}",
            creso.attrname(),
            text()
        ))
        .from_cause(err)
    })
}

/// `pydate_to_dt64(val, &dts, creso)`.
fn pydate_to_dt64(date: &Date, creso: Reso) -> PdResult<i64> {
    let dts = Dts::new(
        date.year,
        date.month.cast_signed(),
        date.day.cast_signed(),
        0,
        0,
        0,
        0,
    );
    dts.to_value(creso).map_err(|err| {
        PdError::oob_datetime(format!(
            "Out of bounds {} timestamp: {}",
            creso.attrname(),
            date.isoformat()
        ))
        .from_cause(err)
    })
}

/// The fields of a `datetime` or `Timestamp` element.
fn datetime_fields(e: &Element) -> Option<(DtFields, Option<&Timestamp>, Reso)> {
    match e {
        Element::DateTime(d) => Some((DtFields::of_datetime(&d.dt), None, Reso::Us)),
        Element::Timestamp(t) => Some((DtFields::of_timestamp(t), Some(t), t.reso())),
        _ => None,
    }
}

fn element_str(e: &Element) -> String {
    match e {
        Element::DateTime(d) => d.dt.str().unwrap_or_default(),
        Element::Timestamp(t) => t.str().unwrap_or_default(),
        _ => String::new(),
    }
}

// ---------------------------------------------------------------- array_to_datetime

/// `tslib.array_to_datetime(values, errors, utc=utc, creso=creso,
/// unit_for_numerics=unit)`: the int64 values (UTC where aware), their unit and the zone
/// found in the values.
pub(crate) fn array_to_datetime(
    values: &[Element],
    errors: &str,
    utc: bool,
    creso: Option<Reso>,
    unit_for_numerics: Option<&str>,
) -> PdResult<(Vec<i64>, Reso, Option<Zone>)> {
    array_to_datetime_warned(values, errors, utc, creso, unit_for_numerics, &mut false)
}

/// [`array_to_datetime`] with its `warned_quarter`, which the second pass keeps.
fn array_to_datetime_warned(
    values: &[Element],
    errors: &str,
    utc: bool,
    creso: Option<Reso>,
    unit_for_numerics: Option<&str>,
    warned_quarter: &mut bool,
) -> PdResult<(Vec<i64>, Reso, Option<Zone>)> {
    let coerce = errors == "coerce";
    let infer = creso.is_none();
    let abbrev = creso.map_or("ns", Reso::abbrev);
    let (unit_text, int_reso) = match unit_for_numerics {
        None => (
            abbrev.to_owned(),
            if infer {
                Reso::Ns
            } else {
                creso.unwrap_or(Reso::Ns)
            },
        ),
        Some(u) => (u.to_owned(), default_reso(npy_unit(u)?)),
    };
    let mut state = ParseState::new(creso);
    let mut creso_now = creso;
    let mut tz_out: Option<Zone> = None;
    let mut out = Vec::with_capacity(values.len());
    for val in values {
        let result = convert_element(
            val,
            &mut state,
            &mut creso_now,
            infer,
            &mut tz_out,
            utc,
            &unit_text,
            int_reso,
            warned_quarter,
        );
        match result {
            Ok(v) => out.push(v),
            Err(e) if caught(&e) => {
                if coerce {
                    out.push(NAT);
                } else {
                    return Err(e);
                }
            }
            Err(e) => return Err(e),
        }
    }
    let tz_out = state.check_for_mixed_inputs(tz_out, utc)?;
    if infer {
        if state.creso_ever_changed {
            return array_to_datetime_warned(
                values,
                errors,
                utc,
                state.creso,
                Some(&unit_text),
                warned_quarter,
            );
        }
        return Ok((out, state.creso.unwrap_or(Reso::S), tz_out));
    }
    Ok((out, creso.unwrap_or(Reso::Ns), tz_out))
}

/// `tslib.array_to_datetime_with_tz(values, tz, dayfirst=False, yearfirst=False,
/// creso)`: the UTC values of the elements in `tz` and their unit. A string (but `"now"`
/// and `"today"`) is parsed without the zone; its wall time is localized with the others
/// in one `tz_localize_to_utc` (`ambiguous="raise"`), and a wall time `dateutil` parsed
/// is localized by its `fold` like a `datetime`. Numbers are UTC epochs in nanoseconds.
pub(crate) fn array_to_datetime_with_tz(
    values: &[Element],
    tz: &Zone,
    creso: Option<Reso>,
    warned_quarter: &mut bool,
) -> PdResult<(Vec<i64>, Reso)> {
    let infer = creso.is_none();
    let abbrev_reso = creso.unwrap_or(Reso::Ns);
    let abbrev = abbrev_reso.abbrev();
    let mut state = ParseState::new(creso);
    let mut creso_now = creso;
    let mut result = Vec::with_capacity(values.len());
    let mut wall_mask = vec![false; values.len()];
    for (i, item) in values.iter().enumerate() {
        let mut is_wall = false;
        let mut ival = NAT;
        if !is_null(item) {
            let mut obj = match item {
                Element::Str(text) if text != "now" && text != "today" => {
                    let mut obj =
                        crate::parse::convert_str_to_tsobject(text, None, Some(warned_quarter))?;
                    is_wall = obj.tz.is_none();
                    if is_wall && crate::parse::parsed_by_dateutil(text) {
                        let dts = obj.dts;
                        let naive = Naive::new(
                            dts.year,
                            i64::from(dts.month),
                            i64::from(dts.day),
                            i64::from(dts.hour),
                            i64::from(dts.min),
                            i64::from(dts.sec),
                            i64::from(dts.us),
                        )?;
                        let fields = DtFields::of_naive(naive, obj.fold, None);
                        obj = convert_datetime_to_tsobject(
                            &fields,
                            Some(tz),
                            dts.ps / 1000,
                            obj.reso,
                        )?;
                        is_wall = false;
                    }
                    obj
                }
                Element::Str(text) => {
                    crate::parse::convert_str_to_tsobject(text, Some(tz), Some(warned_quarter))?
                }
                other => convert_to_tsobject_out(
                    &ts_input(other)?,
                    Some(tz),
                    Some(abbrev),
                    0,
                    Some(abbrev_reso),
                )?,
            };
            if obj.value != NAT {
                state.update_creso(obj.reso);
                if infer {
                    creso_now = state.creso;
                }
                ensure_reso(&mut obj, creso_now.unwrap_or(Reso::Ns), item)?;
            }
            ival = obj.value;
            if is_wall && ival != NAT {
                let target = creso_now.unwrap_or(Reso::Ns);
                let margin = 2 * target.per_day();
                if ival > i64::MAX - margin || ival < i64::MIN + margin {
                    // Localizing could overflow int64: the conversion of the element with
                    // the zone, which checks for overflows.
                    let input = ts_input(item)?;
                    let mut obj = match &input {
                        TsInput::Str(text) => crate::parse::convert_str_to_tsobject(
                            text,
                            Some(tz),
                            Some(warned_quarter),
                        )?,
                        _ => convert_to_tsobject_out(&input, Some(tz), Some(abbrev), 0, None)?,
                    };
                    ensure_reso(&mut obj, target, item)?;
                    ival = obj.value;
                } else {
                    wall_mask[i] = true;
                }
            }
        }
        result.push(ival);
    }
    if infer && state.creso_ever_changed {
        return array_to_datetime_with_tz(values, tz, state.creso, warned_quarter);
    }
    let reso = creso_now.unwrap_or(Reso::S);
    if wall_mask.iter().any(|&w| w) {
        let walls: Vec<i64> = result
            .iter()
            .zip(&wall_mask)
            .filter(|(_, w)| **w)
            .map(|(v, _)| *v)
            .collect();
        let utc = crate::zone::tz_localize_to_utc(
            &walls,
            Some(tz),
            &Ambiguous::Raise,
            &Nonexistent::Raise,
            reso,
        )?;
        let mut localized = utc.into_iter();
        for (value, _) in result.iter_mut().zip(&wall_mask).filter(|(_, w)| **w) {
            *value = localized.next().unwrap_or(NAT);
        }
    }
    Ok((result, reso))
}

/// The `TsInput` of an element that is not null; `TypeError` for a `bool`, as
/// `convert_to_tsobject` raises it.
fn ts_input(item: &Element) -> PdResult<TsInput> {
    Ok(match item {
        Element::None | Element::NaT => TsInput::Null,
        Element::Int(i) => TsInput::Int(*i),
        Element::BigInt(b) => match b.to_i64() {
            Some(i) => TsInput::Int(i),
            // `<int64_t>ts` overflows.
            None => {
                return Err(PdError::oob_datetime(format!(
                    "Out of bounds timestamp {}",
                    b.to_str_checked()?
                )));
            }
        },
        Element::Float(f) => TsInput::Float(*f),
        Element::Str(s) => TsInput::Str(s.clone()),
        Element::DateTime(d) => TsInput::DateTime(d.clone()),
        Element::Date(d) => TsInput::Date(*d),
        Element::Timestamp(t) => TsInput::Timestamp(t.clone()),
        Element::Bool(b) => {
            let text = if *b { "True" } else { "False" };
            return Err(PdError::type_error(format!(
                "Cannot convert input [{text}] of type <class 'bool'> to Timestamp"
            )));
        }
    })
}

/// `_TSObject.ensure_reso(creso, val, round_ok=True)`.
fn ensure_reso(obj: &mut TsObject, creso: Reso, item: &Element) -> PdResult<()> {
    if obj.reso != creso {
        obj.value = convert_reso(obj.value, obj.reso, creso, true).map_err(|err| {
            if err.is_overflow_error() {
                PdError::oob_datetime(format!(
                    "Out of bounds {} timestamp: {}",
                    creso.attrname(),
                    item_str(item)
                ))
                .from_cause(err)
            } else {
                err
            }
        })?;
        obj.reso = creso;
    }
    Ok(())
}

/// `str(val)` of an element.
fn item_str(item: &Element) -> String {
    match item {
        Element::None => "None".to_owned(),
        Element::NaT => "NaT".to_owned(),
        Element::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
        Element::Int(i) => i.to_string(),
        Element::BigInt(b) => b.to_string(),
        Element::Float(f) => eos_numeric::pyfmt::float_repr(*f),
        Element::Str(s) => s.clone(),
        Element::Date(d) => d.isoformat(),
        Element::DateTime(_) | Element::Timestamp(_) => element_str(item),
    }
}

#[allow(clippy::too_many_arguments)]
fn convert_element(
    val: &Element,
    state: &mut ParseState,
    creso: &mut Option<Reso>,
    infer: bool,
    tz_out: &mut Option<Zone>,
    utc: bool,
    unit: &str,
    int_reso: Reso,
    warned_quarter: &mut bool,
) -> PdResult<i64> {
    let update = |state: &mut ParseState, creso: &mut Option<Reso>, item: Reso| {
        state.update_creso(item);
        if infer {
            *creso = state.creso;
        }
    };
    let current = |c: &Option<Reso>| c.unwrap_or(Reso::Ns);
    if is_null(val) {
        return Ok(NAT);
    }
    if let Some((fields, ts, item)) = datetime_fields(val) {
        update(state, creso, item);
        *tz_out = state.process_datetime(fields.tz.as_ref(), tz_out.clone(), utc)?;
        return parse_pydatetime(&fields, ts, &|| element_str(val), current(creso));
    }
    match val {
        Element::Date(d) => {
            update(state, creso, Reso::S);
            let v = pydate_to_dt64(d, current(creso))?;
            state.found_other = true;
            Ok(v)
        }
        Element::Int(i) => {
            if *i == NAT {
                return Ok(NAT);
            }
            update(state, creso, int_reso);
            let v = cast_from_unit(Number::Int(*i), Some(unit), current(creso))?;
            state.found_other = true;
            Ok(v)
        }
        Element::BigInt(b) => {
            if let Some(i) = b.to_i64() {
                return convert_element(
                    &Element::Int(i),
                    state,
                    creso,
                    infer,
                    tz_out,
                    utc,
                    unit,
                    int_reso,
                    warned_quarter,
                );
            }
            update(state, creso, int_reso);
            Err(big_int_out_of_bounds(b, unit)?)
        }
        Element::Float(f) => {
            if *f == -9.223_372_036_854_776e18 {
                return Ok(NAT);
            }
            // `float.is_integer()`: false for infinities.
            let item = if f.is_finite() && f.trunc() == *f {
                int_reso
            } else {
                Reso::Ns
            };
            update(state, creso, item);
            let v = cast_from_unit(Number::Float(*f), Some(unit), current(creso))?;
            state.found_other = true;
            Ok(v)
        }
        Element::Str(s) => {
            if let Some(v) = parse_today_now(s, utc, current(creso), infer)? {
                update(state, creso, Reso::Us);
                return Ok(v);
            }
            let mut obj = crate::parse::convert_str_to_tsobject(s, None, Some(warned_quarter))?;
            if obj.value == NAT {
                return Ok(NAT);
            }
            update(state, creso, obj.reso);
            let target = current(creso);
            if obj.reso != target {
                obj.value = convert_reso(obj.value, obj.reso, target, false).map_err(|err| {
                    if err.is_overflow_error() {
                        PdError::oob_datetime(format!(
                            "Out of bounds {} timestamp: {s}",
                            target.attrname()
                        ))
                        .from_cause(err)
                    } else {
                        err
                    }
                })?;
            }
            match &obj.tz {
                Some(zone) => {
                    state.add_offset(Offset::Seconds(offset_seconds(zone)?));
                    state.found_aware_str = true;
                }
                None => {
                    state.add_offset(Offset::Naive);
                    state.found_naive_str = true;
                }
            }
            Ok(obj.value)
        }
        Element::Bool(_) => Err(PdError::type_error(
            "<class 'bool'> is not convertible to datetime",
        )),
        _ => Err(not_ported("this element")),
    }
}

/// The error of `cast_from_unit(ts, unit)` for an int beyond int64: the `OverflowError` of
/// `np.datetime64(ts, unit)` for Y and M, else of `<int64_t>ts`, raised as
/// `OutOfBoundsDatetime` (the `ValueError` of `str()` of an int of more than 4,300 digits
/// in its place). `array_to_datetime` has read the unit before any element.
fn big_int_out_of_bounds(b: &BigInt, unit: &str) -> PdResult<PdError> {
    let overflow = if matches!(unit, "Y" | "M") {
        "int too big to convert"
    } else {
        "Python int too large to convert to C long"
    };
    Ok(PdError::oob_datetime(format!(
        "cannot convert input {} with the unit '{unit}'",
        b.to_str_checked()?
    ))
    .from_cause(PdError::overflow(overflow)))
}

// ---------------------------------------------------------------- array_strptime

/// `format_is_iso(f)`.
pub fn format_is_iso(f: &str) -> bool {
    if f == "%Y%m" {
        return false;
    }
    let Some(rest) = f.strip_prefix("%Y") else {
        return false;
    };
    if rest.is_empty() {
        return true;
    }
    let (sep, rest) = match rest.strip_prefix("%m") {
        Some(r) => ("", r),
        None => {
            let Some(c) = rest.chars().next().filter(|c| "-/ \\.".contains(*c)) else {
                return false;
            };
            let after = &rest[c.len_utf8()..];
            match after.strip_prefix("%m") {
                Some(r) => (&rest[..c.len_utf8()], r),
                None => return false,
            }
        }
    };
    if rest.is_empty() {
        return true;
    }
    let Some(rest) = rest.strip_prefix(sep).and_then(|r| r.strip_prefix("%d")) else {
        return false;
    };
    let tail = [
        &["T%H", " %H"][..],
        &[":%M"][..],
        &[":%S"][..],
        &["%z", ".%f%z", ".%f"][..],
    ];
    let mut rest = rest;
    for options in tail {
        if rest.is_empty() {
            return true;
        }
        let Some(r) = options.iter().find_map(|o| rest.strip_prefix(o)) else {
            return false;
        };
        rest = r;
    }
    rest.is_empty()
}

/// The message suffix `array_strptime` puts on a `ValueError`.
const STRPTIME_HINT: &str = ". You might want to try:\n    - passing `format` if your strings have a consistent format;\n    - passing `format='ISO8601'` if your strings are all ISO8601 but not necessarily in exactly the same format;\n    - passing `format='mixed'`, and the format will be inferred for each element individually. You might want to use `dayfirst` alongside this.";

/// `strptime.array_strptime(values, fmt, exact, errors, utc, creso)` for `"ISO8601"` and
/// the formats `format_is_iso` accepts.
fn array_strptime(
    values: &[Element],
    fmt: &str,
    exact: bool,
    errors: &str,
    utc: bool,
    creso: Option<Reso>,
) -> PdResult<(Vec<i64>, Reso, Option<Zone>)> {
    let iso = format_is_iso(fmt);
    strptime::validate_fmt(fmt)?;
    let regex = strptime::format_regex(fmt, exact)?;
    let mut warned_numeric = false;
    let coerce = errors == "coerce";
    let infer = creso.is_none();
    let mut state = ParseState::new(creso);
    let mut creso_now = creso;
    let mut tz_out: Option<Zone> = None;
    let mut out = Vec::with_capacity(values.len());
    for val in values {
        let result = strptime_element(
            val,
            fmt,
            iso,
            exact,
            &regex,
            &mut warned_numeric,
            &mut state,
            &mut creso_now,
            infer,
            &mut tz_out,
            utc,
        );
        match result {
            Ok(v) => out.push(v),
            Err(mut e) if e.is_value_error() => {
                if coerce {
                    out.push(NAT);
                } else {
                    e.message.push_str(STRPTIME_HINT);
                    return Err(e);
                }
            }
            Err(e) => return Err(e),
        }
    }
    let tz_out = state.check_for_mixed_inputs(tz_out, utc)?;
    if infer {
        if state.creso_ever_changed {
            return array_strptime(values, fmt, exact, errors, utc, state.creso);
        }
        return Ok((out, state.creso.unwrap_or(Reso::S), tz_out));
    }
    Ok((out, creso.unwrap_or(Reso::Ns), tz_out))
}

#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
fn strptime_element(
    val: &Element,
    fmt: &str,
    iso: bool,
    exact: bool,
    regex: &Regex,
    warned_numeric: &mut bool,
    state: &mut ParseState,
    creso: &mut Option<Reso>,
    infer: bool,
    tz_out: &mut Option<Zone>,
    utc: bool,
) -> PdResult<i64> {
    let update = |state: &mut ParseState, creso: &mut Option<Reso>, item: Reso| {
        state.update_creso(item);
        if infer {
            *creso = state.creso;
        }
    };
    let current = |c: &Option<Reso>| c.unwrap_or(Reso::Ns);
    let text = match val {
        Element::Str(s) => {
            if s.is_empty() || is_nat_string(s) {
                return Ok(NAT);
            }
            s.clone()
        }
        e if is_null(e) => return Ok(NAT),
        Element::DateTime(_) | Element::Timestamp(_) => {
            let Some((fields, ts, item)) = datetime_fields(val) else {
                return Err(not_ported("this element"));
            };
            update(state, creso, item);
            *tz_out = state.process_datetime(fields.tz.as_ref(), tz_out.clone(), utc)?;
            return parse_pydatetime(
                &fields,
                ts,
                &|| element_str(val),
                state.creso.unwrap_or(Reso::Ns),
            );
        }
        Element::Date(d) => {
            state.found_other = true;
            update(state, creso, Reso::S);
            return pydate_to_dt64(d, current(creso));
        }
        Element::Float(f) if *f == -9.223_372_036_854_776e18 => return Ok(NAT),
        Element::Int(i) if *i == NAT => return Ok(NAT),
        Element::BigInt(b) if b.to_i64() == Some(NAT) => return Ok(NAT),
        Element::Int(_) | Element::Float(_) | Element::BigInt(_) => {
            if !*warned_numeric {
                warn::warn(
                    "Pandas4Warning",
                    "Parsing integer or float values with a format in to_datetime is \
                     deprecated. In a future version these will be interpreted as epochs via \
                     the 'unit' keyword instead. Cast them to strings first to retain the \
                     current behavior.",
                );
                *warned_numeric = true;
            }
            match val {
                Element::Int(i) => i.to_string(),
                Element::BigInt(b) => b.to_str_checked()?,
                Element::Float(f) => eos_numeric::pyfmt::float_repr(*f),
                _ => return Err(not_ported("this element")),
            }
        }
        Element::Bool(b) => if *b { "True" } else { "False" }.to_owned(),
        _ => return Err(not_ported("this element")),
    };
    let parsed = if fmt == "ISO8601" {
        parse_iso_8601(&text)
    } else if iso {
        parse_iso_8601_format(&text, fmt, exact)
    } else {
        None
    };
    if let Some(parsed) = parsed {
        let item = parsed.bestunit.supported().max(Reso::Us);
        update(state, creso, item);
        let target = current(creso);
        let mut value = parsed.dts.to_value(target).map_err(|err| {
            PdError::oob_datetime(format!(
                "Out of bounds {} timestamp: {text}",
                target.attrname()
            ))
            .from_cause(err)
        })?;
        match parsed.tzoffset {
            Some(minutes) => {
                let nsecs = i64::from(minutes) * 60;
                state.add_offset(Offset::Seconds(nsecs));
                state.found_aware_str = true;
                value = value
                    .checked_sub(nsecs * target.per_second())
                    .ok_or_else(|| {
                        PdError::oob_datetime(format!(
                            "Out of bounds {} timestamp: {text}",
                            target.attrname()
                        ))
                    })?;
                check_nat_sentinel(value, &parsed.dts, target)?;
            }
            None => {
                state.add_offset(Offset::Naive);
                state.found_naive_str = true;
                check_nat_sentinel(value, &parsed.dts, target)?;
            }
        }
        return Ok(value);
    }
    if let Some(v) = parse_today_now(&text, utc, current(creso), infer)? {
        update(state, creso, Reso::Us);
        return Ok(v);
    }
    if fmt == "ISO8601" {
        return Err(PdError::value(format!(
            "Time data {text} is not ISO8601 format"
        )));
    }
    let (dts, tz, item) = strptime::parse_with_format(&text, fmt, exact, regex)?;
    update(state, creso, item.max(Reso::Us));
    let target = current(creso);
    let mut value = dts.to_value(target).map_err(|err| {
        PdError::oob_datetime(format!(
            "Out of bounds {} timestamp: {text}",
            target.attrname()
        ))
        .from_cause(err)
    })?;
    match tz {
        Some(ParsedTz::Offset(seconds)) => {
            value = value
                .checked_sub(seconds * target.per_second())
                .ok_or_else(|| {
                    PdError::oob_datetime(format!(
                        "Out of bounds {} timestamp: {text}",
                        target.attrname()
                    ))
                })?;
            check_nat_sentinel(value, &dts, target)?;
            state.add_offset(Offset::Seconds(seconds));
            state.found_aware_str = true;
        }
        Some(ParsedTz::Zone(tz)) => {
            let zone = Zone::Py(tz);
            let ival = value;
            value = tz_localize_to_utc_single(
                ival,
                Some(&zone),
                &Ambiguous::Raise,
                &Nonexistent::Raise,
                target,
            )?;
            if ival != NAT {
                check_nat_sentinel(value, &dts, target)?;
            }
            // `(ival - iresult[i])` in Python ints, floor-divided to seconds.
            let shift = i128::from(ival) - i128::from(value);
            let per_second = i128::from(target.per_second());
            let seconds = if target == Reso::S {
                shift
            } else {
                shift.div_euclid(per_second)
            };
            state.add_offset(Offset::Seconds(
                i64::try_from(seconds).map_err(|_| not_ported("this offset"))?,
            ));
            state.found_aware_str = true;
        }
        None => {
            check_nat_sentinel(value, &dts, target)?;
            state.found_naive_str = true;
            state.add_offset(Offset::Naive);
        }
    }
    Ok(value)
}

// ---------------------------------------------------------------- the C parser with a format

#[derive(Clone, Copy, PartialEq, Eq)]
enum Requirement {
    Partial,
    Exact,
}

enum Compared {
    Success,
    Partial,
    Error,
}

/// The format pointer and `characters_remaining` of `compare_format`.
struct FormatCursor<'a> {
    format: &'a [u8],
    pos: usize,
    requirement: Requirement,
}

impl FormatCursor<'_> {
    fn remaining(&self) -> usize {
        self.format.len() - self.pos
    }

    /// `compare_format(&format, &format_len, compare_to, n, requirement)`.
    fn compare(&mut self, to: &[u8]) -> Compared {
        if self.requirement == Requirement::Partial && self.remaining() == 0 {
            return Compared::Partial;
        }
        if self.remaining() < to.len() {
            return Compared::Error;
        }
        // `strncmp` stops at a NUL in both.
        let got = &self.format[self.pos..self.pos + to.len()];
        let differ = got.iter().zip(to).find(|(a, b)| a != b || **a == 0);
        if differ.is_some_and(|(a, b)| a != b) {
            return Compared::Error;
        }
        self.pos += to.len();
        Compared::Success
    }
}

/// `parse_iso_8601_datetime(str, len, want_exc=0, ..., format, format_len,
/// EXACT_MATCH or PARTIAL_MATCH)`: `None` on a parse error or a field out of range.
#[allow(clippy::too_many_lines)]
fn parse_iso_8601_format(s: &str, format: &str, exact: bool) -> Option<IsoParsed> {
    let b = s.as_bytes();
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    let digit = |i: usize| at(i).is_ascii_digit();
    let space = |c: u8| matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r');
    let val = |i: usize| i32::from(at(i)) - i32::from(b'0');
    let mut f = FormatCursor {
        format: format.as_bytes(),
        pos: 0,
        requirement: if exact {
            Requirement::Exact
        } else {
            Requirement::Partial
        },
    };
    let mut out = Dts {
        month: 1,
        day: 1,
        ..Dts::default()
    };
    let mut bestunit = NpyUnit::Generic;
    let mut tzoffset: Option<i32> = None;
    let mut i = 0usize;
    let sublen = |i: usize| b.len().saturating_sub(i);
    macro_rules! compare {
        ($to:expr) => {
            match f.compare($to) {
                Compared::Error => return None,
                Compared::Partial => {
                    return Some(IsoParsed {
                        dts: out,
                        bestunit,
                        tzoffset,
                    })
                }
                Compared::Success => {}
            }
        };
    }
    macro_rules! finish {
        () => {
            return Some(IsoParsed {
                dts: out,
                bestunit,
                tzoffset,
            })
        };
    }
    while sublen(i) > 0 && space(at(i)) {
        i += 1;
        compare!(b" ");
    }
    if at(i) == b'-' {
        i += 1;
    }
    if sublen(i) == 0 {
        return None;
    }
    compare!(b"%Y");
    out.year = 0;
    if at(0) == b'-' {
        let mut numdigits = 0;
        while numdigits < 4 && sublen(i) > 0 && digit(i) {
            out.year = 10 * out.year + i64::from(val(i));
            i += 1;
            numdigits += 1;
        }
        if numdigits == 0 {
            return None;
        }
        out.year = -out.year;
    } else if sublen(i) >= 4 && digit(i) && digit(i + 1) && digit(i + 2) && digit(i + 3) {
        out.year = i64::from(1000 * val(i) + 100 * val(i + 1) + 10 * val(i + 2) + val(i + 3));
        i += 4;
    }
    let leap = is_leapyear(out.year);
    if sublen(i) == 0 {
        if f.remaining() > 0 {
            return None;
        }
        bestunit = NpyUnit::Year;
        finish!();
    }
    let mut ymd_sep = 0u8;
    let has_ymd_sep = !digit(i);
    if has_ymd_sep {
        let c = at(i);
        if !matches!(c, b'-' | b'.' | b'/' | b'\\' | b' ') {
            return None;
        }
        ymd_sep = c;
        i += 1;
        compare!(&[ymd_sep]);
        if sublen(i) == 0 || !digit(i) {
            return None;
        }
    }
    compare!(b"%m");
    out.month = val(i);
    i += 1;
    if digit(i) {
        out.month = 10 * out.month + val(i);
        i += 1;
    } else if !has_ymd_sep {
        return None;
    }
    if !(1..=12).contains(&out.month) {
        return None;
    }
    if sublen(i) == 0 {
        bestunit = NpyUnit::Month;
        if !has_ymd_sep || f.remaining() > 0 {
            return None;
        }
        finish!();
    }
    if has_ymd_sep {
        if at(i) != ymd_sep || sublen(i) == 1 {
            return None;
        }
        i += 1;
        compare!(&[ymd_sep]);
    }
    compare!(b"%d");
    if !digit(i) {
        return None;
    }
    out.day = val(i);
    i += 1;
    if digit(i) {
        out.day = 10 * out.day + val(i);
        i += 1;
    } else if !has_ymd_sep {
        return None;
    }
    let month_days = days_in_month(if leap { 2000 } else { 2001 }, out.month);
    if out.day < 1 || out.day > month_days {
        return None;
    }
    if sublen(i) == 0 {
        if f.remaining() > 0 {
            return None;
        }
        bestunit = NpyUnit::Day;
        finish!();
    }
    if (at(i) != b'T' && at(i) != b' ') || sublen(i) == 1 {
        return None;
    }
    compare!(&[at(i)]);
    i += 1;
    compare!(b"%H");
    if !digit(i) {
        return None;
    }
    out.hour = val(i);
    bestunit = NpyUnit::Hour;
    i += 1;
    let mut hour_was_2_digits = false;
    if digit(i) {
        hour_was_2_digits = true;
        out.hour = 10 * out.hour + val(i);
        i += 1;
        if out.hour >= 24 {
            return None;
        }
    }
    let mut timezone = false;
    let mut has_hms_sep = false;
    if sublen(i) == 0 {
        if !hour_was_2_digits || f.remaining() > 0 {
            return None;
        }
        bestunit = NpyUnit::Hour;
        finish!();
    }
    if at(i) == b':' {
        has_hms_sep = true;
        i += 1;
        if sublen(i) == 0 || !digit(i) {
            return None;
        }
        compare!(b":");
    } else if !digit(i) {
        if !hour_was_2_digits {
            return None;
        }
        timezone = true;
    }
    if !timezone {
        compare!(b"%M");
        out.min = val(i);
        bestunit = NpyUnit::Minute;
        i += 1;
        if digit(i) {
            out.min = 10 * out.min + val(i);
            i += 1;
            if out.min >= 60 {
                return None;
            }
        } else if !has_hms_sep {
            return None;
        }
        if sublen(i) == 0 {
            bestunit = NpyUnit::Minute;
            if f.remaining() > 0 {
                return None;
            }
            finish!();
        }
        if has_hms_sep && at(i) == b':' {
            compare!(b":");
            i += 1;
            if sublen(i) == 0 || !digit(i) {
                return None;
            }
        } else if !has_hms_sep && digit(i) {
        } else {
            timezone = true;
        }
    }
    if !timezone {
        compare!(b"%S");
        out.sec = val(i);
        i += 1;
        if digit(i) {
            out.sec = 10 * out.sec + val(i);
            i += 1;
            if out.sec >= 60 {
                return None;
            }
        } else if !has_hms_sep {
            return None;
        }
        if sublen(i) > 0 && at(i) == b'.' {
            i += 1;
            compare!(b".");
            compare!(b"%f");
            let read6 = |i: &mut usize| {
                let mut v = 0;
                let mut n = 0;
                for _ in 0..6 {
                    v *= 10;
                    if sublen(*i) > 0 && digit(*i) {
                        v += val(*i);
                        *i += 1;
                        n += 1;
                    }
                }
                (v, n)
            };
            let (us, n) = read6(&mut i);
            out.us = us;
            if sublen(i) == 0 || !digit(i) {
                bestunit = if n > 3 {
                    NpyUnit::Micro
                } else {
                    NpyUnit::Milli
                };
            } else {
                let (ps, n) = read6(&mut i);
                out.ps = ps;
                if sublen(i) == 0 || !digit(i) {
                    bestunit = if n > 3 { NpyUnit::Pico } else { NpyUnit::Nano };
                } else {
                    let (atto, n) = read6(&mut i);
                    out.atto = atto;
                    bestunit = if n > 3 { NpyUnit::Atto } else { NpyUnit::Femto };
                }
            }
        } else {
            bestunit = NpyUnit::Second;
        }
    }
    // parse_timezone:
    while sublen(i) > 0 && space(at(i)) {
        i += 1;
        compare!(b" ");
    }
    if sublen(i) == 0 {
        if f.remaining() > 0 {
            return None;
        }
        finish!();
    }
    if at(i) == b'Z' {
        compare!(b"%z");
        tzoffset = Some(0);
        if sublen(i) == 1 {
            if f.remaining() > 0 {
                return None;
            }
            finish!();
        }
        i += 1;
    } else if at(i) == b'-' || at(i) == b'+' {
        compare!(b"%z");
        let neg = at(i) == b'-';
        i += 1;
        let mut hours;
        let mut minutes = 0;
        if sublen(i) >= 2 && digit(i) && digit(i + 1) {
            hours = 10 * val(i) + val(i + 1);
            i += 2;
            if hours >= 24 {
                return None;
            }
        } else if sublen(i) >= 1 && digit(i) {
            hours = val(i);
            i += 1;
        } else {
            return None;
        }
        if sublen(i) > 0 {
            if at(i) == b':' {
                i += 1;
            }
            if sublen(i) >= 2 && digit(i) && digit(i + 1) {
                minutes = 10 * val(i) + val(i + 1);
                i += 2;
                if minutes >= 60 {
                    return None;
                }
            } else if sublen(i) >= 1 && digit(i) {
                minutes = val(i);
                i += 1;
            } else {
                return None;
            }
        }
        if neg {
            hours = -hours;
            minutes = -minutes;
        }
        tzoffset = Some(60 * hours + minutes);
    }
    while sublen(i) > 0 && space(at(i)) {
        i += 1;
        compare!(b" ");
    }
    if sublen(i) != 0 || f.remaining() != 0 {
        return None;
    }
    finish!();
}

// ---------------------------------------------------------------- helpers of the format parser

/// Python's `\s` for `str` patterns (`str.isspace`).
pub(crate) const PY_SPACE: &str = r"[\t\n\x0b\x0c\r\x1c-\x1f \x85\xa0\u{1680}\u{2000}-\u{200a}\u{2028}\u{2029}\u{202f}\u{205f}\u{3000}]";

/// `parse_timezone_directive(z)`: the offset in seconds.
pub(crate) fn timezone_directive(z: &str) -> PdResult<i64> {
    if z == "Z" {
        return Ok(0);
    }
    let mut z: Vec<char> = z.chars().collect();
    if z.get(3) == Some(&':') {
        z.remove(3);
        if z.len() > 5 {
            if z.get(5) != Some(&':') {
                let shown: String = z.iter().collect();
                return Err(PdError::value(format!("Inconsistent use of : in {shown}")));
            }
            z.remove(5);
        }
    }
    let slice =
        |a: usize, b: usize| -> String { z.iter().skip(a).take(b.saturating_sub(a)).collect() };
    let hours = py_int(&slice(1, 3))?;
    let minutes = py_int(&slice(3, 5))?;
    let seconds_text = slice(5, 7);
    let seconds = if seconds_text.is_empty() {
        0
    } else {
        py_int(&seconds_text)?
    };
    let remainder = slice(8, z.len());
    let mut padded = remainder.clone();
    padded.extend(std::iter::repeat_n(
        '0',
        6usize.saturating_sub(remainder.chars().count()),
    ));
    let microseconds = py_int(&padded)?;
    let mut total = hours * 60 + minutes + seconds / 60 + microseconds / 60_000_000;
    if z.first() == Some(&'-') {
        total = -total;
    }
    fixed_zone(total * 60)?;
    Ok(total * 60)
}

// ---------------------------------------------------------------- guess_datetime_format

/// `tslib.first_non_null`'s test of an element.
fn not_null(e: &Element) -> bool {
    match e {
        e if is_null(e) => false,
        Element::Str(s) => !(s.is_empty() || is_nat_string(s) || s == "now" || s == "today"),
        _ => true,
    }
}

/// `_guess_datetime_format_for_array(arr)`, with its warning where the format of the first
/// string is not guessed and more values follow.
fn guess_format_for_array(values: &[Element]) -> PdResult<Option<String>> {
    let Some(position) = values.iter().position(not_null) else {
        return Ok(None);
    };
    let Element::Str(text) = &values[position] else {
        return Ok(None);
    };
    let guessed = guess_datetime_format(text)?;
    if guessed.is_none() && values[position + 1..].iter().any(not_null) {
        warn::warn(
            "UserWarning",
            "Could not infer format, so each element will be parsed individually, falling \
             back to `dateutil`. To ensure parsing is consistent and as-expected, please \
             specify a format.",
        );
    }
    Ok(guessed)
}

/// `parsed_datetime.strftime(fmt)` (CPython's `wrap_strftime` on glibc, from `eos-time`).
fn strftime(fields: &DtFields, fmt: &str) -> PdResult<String> {
    let n = &fields.naive;
    let date = Date::new(
        n.year,
        i64::from(n.month),
        i64::from(n.day),
        eos_time::datetime::DateClass::Stdlib,
    )?;
    let mut tm = date.timetuple();
    tm.hour = n.hour;
    tm.minute = n.minute;
    tm.second = n.second;
    let (offset, name) = match &fields.tz {
        Some(zone) => {
            // `timetuple()`: `tm_isdst` from `dst()`.
            tm.isdst = match zone.dst(n, fields.fold)? {
                None => -1,
                Some(d) => i32::from(d.total_microseconds() != 0),
            };
            (
                Some(zone.utcoffset(n, fields.fold)?),
                zone.tzname(n, fields.fold),
            )
        }
        None => (None, None),
    };
    let source = eos_time::strftime::Source {
        tm,
        microsecond: n.microsecond,
        utcoffset: &|| Ok(offset),
        tzname: &|| Ok(name.clone()),
    };
    Ok(eos_time::strftime::wrap_strftime(fmt, &source)?)
}

/// `str.zfill(width)`.
fn zfill(s: &str, width: usize) -> String {
    let n = s.chars().count();
    if n >= width {
        return s.to_owned();
    }
    let pad = "0".repeat(width - n);
    match s.chars().next() {
        Some(c @ ('+' | '-')) => format!("{c}{pad}{}", &s[1..]),
        _ => format!("{pad}{s}"),
    }
}

/// `_fill_token(token, padding)`.
fn fill_token(token: &str, padding: usize) -> PdResult<String> {
    let chars: Vec<char> = token.chars().collect();
    let digit = |c: char| pystr::decimal_value(c).is_some();
    // `re.search(r"\d+\.\d+", token)`.
    let has_decimal = (1..chars.len().saturating_sub(1))
        .any(|i| chars[i] == '.' && digit(chars[i - 1]) && digit(chars[i + 1]));
    if !has_decimal {
        return Ok(zfill(token, padding));
    }
    let parts: Vec<&str> = token.split('.').collect();
    let [seconds, nanos] = parts.as_slice() else {
        return Err(PdError::value("too many values to unpack (expected 2)"));
    };
    let seconds = pystr::int(seconds)?
        .to_i64()
        .ok_or_else(|| not_ported("a token beyond int64"))?;
    let mut nanos: String = (*nanos).to_owned();
    while nanos.chars().count() < 9 {
        nanos.push('0');
    }
    let micros: String = nanos.chars().take(6).collect();
    Ok(format!("{seconds:02}.{micros}"))
}

/// Python's `float(text)` succeeds.
fn parses_as_float(text: &str) -> bool {
    let t = text.trim_matches(pystr::is_space);
    !t.is_empty() && !t.contains('_') && t.parse::<f64>().is_ok()
}

/// `guess_datetime_format(dt_str, dayfirst=False)`: the guess of any directives, ISO
/// 8601 or not (`"14 March 2024"` is `"%d %B %Y"`), checked by `array_strptime` with it.
///
/// # Errors
///
/// What pandas does not catch: the errors of dateutil's parse but `ValueError`,
/// `OverflowError`, `TypeError` and `InvalidOperation`, those of `strftime` of the parsed
/// value and of filling its tokens, and those of the check but `ValueError`
/// (`OutOfBoundsDatetime` included).
pub fn guess_datetime_format(dt_str: &str) -> PdResult<Option<String>> {
    let parsed = match dateutil_parse_for_guess(dt_str) {
        Ok(p) => p,
        Err(e) if caught(&e) || e.class == "InvalidOperation" => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut tokens = dateutil::split(dt_str);
    if parsed.tz.is_some() {
        let n = tokens.len();
        let index = if n > 0 && tokens[n - 1] == "Z" {
            Some(n - 1)
        } else if n > 1 && (tokens[n - 2] == "+" || tokens[n - 2] == "-") {
            Some(n - 2)
        } else if n > 3 && (tokens[n - 4] == "+" || tokens[n - 4] == "-") {
            Some(n - 4)
        } else {
            None
        };
        if let Some(i) = index {
            tokens[i] = strftime(&parsed, "%z")?;
            tokens.truncate(i + 1);
        } else if let Some(i) = tokens.iter().position(|t| t == "GMT") {
            tokens[i] = strftime(&parsed, "%Z")?;
        }
    }
    let attrs: [(&[&str], &str, usize); 20] = [
        (
            &["year", "month", "day", "hour", "minute", "second"],
            "%Y%m%d%H%M%S",
            0,
        ),
        (&["year", "month", "day", "hour", "minute"], "%Y%m%d%H%M", 0),
        (&["year", "month", "day", "hour"], "%Y%m%d%H", 0),
        (&["year", "month", "day"], "%Y%m%d", 0),
        (&["hour", "minute", "second"], "%H%M%S", 0),
        (&["year"], "%Y", 0),
        (&["hour", "minute"], "%H%M", 0),
        (&["month"], "%B", 0),
        (&["month"], "%b", 0),
        (&["month"], "%m", 2),
        (&["day"], "%d", 2),
        (&["hour"], "%H", 2),
        (&["minute"], "%M", 2),
        (&["second"], "%S", 2),
        (&["second", "microsecond"], "%S.%f", 0),
        (&["tzinfo"], "%z", 0),
        (&["tzinfo"], "%Z", 0),
        (&["day_of_week"], "%a", 0),
        (&["day_of_week"], "%A", 0),
        (&["meridiem"], "%p", 0),
    ];
    let mut guess: Vec<Option<&str>> = vec![None; tokens.len()];
    let mut found: Vec<&str> = Vec::new();
    for (names, attr_format, padding) in attrs {
        if names.iter().any(|n| found.contains(n)) {
            continue;
        }
        if parsed.tz.is_none() && (attr_format == "%Z" || attr_format == "%z") {
            continue;
        }
        let formatted = strftime(&parsed, attr_format)?;
        for i in 0..guess.len() {
            if guess[i].is_some() {
                continue;
            }
            let filled = fill_token(&tokens[i], padding)?;
            if filled == formatted {
                guess[i] = Some(attr_format);
                tokens[i] = filled;
                found.extend_from_slice(names);
                break;
            }
        }
    }
    let ymd = ["year", "month", "day"]
        .iter()
        .filter(|n| found.contains(n))
        .count();
    let only_year = guess.len() == 1 && guess[0] == Some("%Y");
    let year_month = guess.len() == 3
        && guess[0] == Some("%Y")
        && guess[1].is_none()
        && guess[2] == Some("%m")
        && tokens[1] == "-";
    if ymd != 3 && !only_year && !year_month {
        return Ok(None);
    }
    let mut output: Vec<String> = Vec::with_capacity(guess.len());
    for (i, g) in guess.iter().enumerate() {
        match g {
            Some(f) => output.push((*f).to_owned()),
            None => {
                if parses_as_float(&tokens[i]) {
                    return Ok(None);
                }
                output.push(tokens[i].clone());
            }
        }
    }
    if output.iter().any(|o| o == "%p")
        && let Some(i) = output.iter().position(|o| o == "%H")
    {
        output[i] = "%I".to_owned();
    }
    let guessed: String = output.concat();
    match array_strptime(
        &[Element::Str(dt_str.to_owned())],
        &guessed,
        true,
        "raise",
        false,
        None,
    ) {
        Ok(_) => {}
        Err(e) if e.is_value_error() => return Ok(None),
        Err(e) => return Err(e),
    }
    if strftime(&parsed, &guessed)? != tokens.concat() {
        return Ok(None);
    }
    // `_maybe_warn_about_dayfirst(guessed_format, dayfirst=False)`.
    if let (Some(day), Some(month)) = (guessed.find("%d"), guessed.find("%m"))
        && day < month
    {
        warn::warn(
            "UserWarning",
            format!(
                "Parsing dates in {guessed} format when dayfirst=False (the default) was \
                 specified. Pass `dayfirst=True` or specify a format to silence this warning."
            ),
        );
    }
    Ok(Some(guessed))
}
