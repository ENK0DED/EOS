//! `pandas.Timedelta` (`timedeltas.pyx`): an `int64` count of a unit (s, ms, us or ns).

use eos_time::pyint::{floor_div, modulo};
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

use eos_time::pyint::BigInt;
use eos_time::timedelta::TimeDelta;

use crate::dts::Dts;
use crate::error::{PdError, PdResult};
use crate::timestamp::{CmpOp, Number, RoundTo, cast_from_unit, int_hash, round_nsint64};
use crate::unit::{NAT, NpyUnit, Reso, convert_reso};

/// `pandas.Timedelta`.
///
/// `==`, the ordering and [`Hash`] go by the elapsed time, so `Timedelta(3600, "s")`
/// equals `Timedelta(hours=1)` in any unit, as pandas compares them, and the two hash
/// alike, as pandas hashes them. [`Timedelta::hash_key`] models Python's `hash()`.
#[derive(Clone, Debug)]
pub struct Timedelta {
    value: i64,
    reso: Reso,
}

/// `Timedelta.components`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Components {
    /// `days`.
    pub days: i64,
    /// `hours`.
    pub hours: i32,
    /// `minutes`.
    pub minutes: i32,
    /// `seconds`.
    pub seconds: i32,
    /// `milliseconds`.
    pub milliseconds: i32,
    /// `microseconds`.
    pub microseconds: i32,
    /// `nanoseconds`.
    pub nanoseconds: i32,
}

/// A Python int or float, with Python's arithmetic.
#[derive(Clone, Debug)]
pub enum PyNum {
    /// `int`.
    Int(BigInt),
    /// `float`.
    Float(f64),
    /// Any other value (such as a `bool`), by `repr(type(value))`: `Timedelta(**kwargs)`
    /// rejects it with `TypeError`.
    Other(String),
}

impl PyNum {
    /// An `int`.
    pub fn int(v: i64) -> PyNum {
        PyNum::Int(BigInt::from(v))
    }

    fn as_f64(&self) -> PdResult<f64> {
        match self {
            PyNum::Int(i) => Ok(i.to_f64()?),
            PyNum::Float(f) => Ok(*f),
            PyNum::Other(class) => Err(not_number(class)),
        }
    }

    fn add(&self, other: &PyNum) -> PdResult<PyNum> {
        Ok(match (self, other) {
            (PyNum::Int(a), PyNum::Int(b)) => PyNum::Int(a.add(b)),
            _ => PyNum::Float(self.as_f64()? + other.as_f64()?),
        })
    }

    fn mul(&self, other: &PyNum) -> PdResult<PyNum> {
        Ok(match (self, other) {
            (PyNum::Int(a), PyNum::Int(b)) => PyNum::Int(a.mul(b)),
            _ => PyNum::Float(self.as_f64()? * other.as_f64()?),
        })
    }

    /// `int(self)`.
    fn to_int(&self) -> PdResult<BigInt> {
        match self {
            PyNum::Int(i) => Ok(i.clone()),
            PyNum::Float(f) => Ok(BigInt::from_f64(*f)?),
            PyNum::Other(class) => Err(not_number(class)),
        }
    }

    /// `repr(self)`.
    pub fn repr(&self) -> String {
        match self {
            PyNum::Int(i) => i.to_string(),
            PyNum::Float(f) => eos_numeric::pyfmt::float_repr(*f),
            PyNum::Other(class) => class.clone(),
        }
    }
}

/// `_to_py_int_float`: the `TypeError` for a value that is neither int nor float.
fn not_number(class: &str) -> PdError {
    PdError::type_error(format!("Invalid type {class}. Must be int or float."))
}

/// What a timedelta is built from.
#[derive(Clone, Debug)]
pub enum TdInput {
    /// Keyword arguments (`weeks`, `days`, ..., `nanoseconds`) in the order given.
    Kwargs(Vec<(String, PyNum)>),
    /// A string.
    Str(String),
    /// An int with `unit`.
    Int(i64),
    /// A float with `unit`.
    Float(f64),
    /// A `datetime.timedelta`.
    PyTimedelta(TimeDelta),
    /// A `Timedelta`.
    Timedelta(Timedelta),
    /// `None`, `NaT` or `NaN`.
    Null,
}

const KWARGS: [&str; 8] = [
    "weeks",
    "days",
    "hours",
    "minutes",
    "seconds",
    "milliseconds",
    "microseconds",
    "nanoseconds",
];

/// `timedelta_abbrevs`.
fn abbrev(unit: &str) -> Option<&'static str> {
    Some(match unit {
        "y" => "Y",
        "m" | "minute" | "min" | "minutes" => "m",
        "w" => "W",
        "d" | "days" | "day" => "D",
        "hours" | "hour" | "hr" | "h" => "h",
        "s" | "seconds" | "sec" | "second" => "s",
        "ms" | "milliseconds" | "millisecond" | "milli" | "millis" => "ms",
        "us" | "microseconds" | "microsecond" | "\u{b5}s" | "micro" | "micros" => "us",
        "ns" | "nanoseconds" | "nano" | "nanos" | "nanosecond" => "ns",
        _ => return None,
    })
}

/// `parse_timedelta_unit(unit)`.
///
/// # Errors
///
/// `ValueError("invalid unit abbreviation: ...")`.
pub fn parse_timedelta_unit(unit: Option<&str>) -> PdResult<String> {
    let Some(unit) = unit else {
        return Ok("ns".to_owned());
    };
    if unit == "M" {
        return Ok(unit.to_owned());
    }
    let unit = match unit {
        "w" => "W",
        "d" => "D",
        "H" => "h",
        "MIN" => "min",
        "S" => "s",
        "MS" => "ms",
        "US" => "us",
        "NS" => "ns",
        other => other,
    };
    abbrev(&eos_time::pystr::lower(unit))
        .map(str::to_owned)
        .ok_or_else(|| PdError::value(format!("invalid unit abbreviation: {unit}")))
}

/// `disallow_ambiguous_unit(unit)`.
fn disallow_ambiguous_unit(unit: Option<&str>) -> PdResult<()> {
    if matches!(unit, Some("Y" | "y" | "M")) {
        return Err(PdError::value(
            "Units 'M', 'Y', and 'y' are no longer supported, as they do not represent \
             unambiguous timedelta values durations.",
        ));
    }
    Ok(())
}

/// `timedelta_from_spec(number, frac, unit)`: nanoseconds as a Python int.
fn timedelta_from_spec(number: &str, frac: &str, unit: &str) -> PdResult<i64> {
    if matches!(unit, "M" | "Y" | "y") {
        return Err(PdError::value(
            "Units 'M', 'Y' and 'y' do not represent unambiguous timedelta values and are not \
             supported.",
        ));
    }
    let unit = parse_timedelta_unit(Some(unit))?;
    let text = format!("{number}.{frac}");
    let value = eos_time::pystr::float(&text)?;
    cast_from_unit(Number::Float(value), Some(&unit), Reso::Ns).map_err(|err| {
        if err.class == "OutOfBoundsDatetime" {
            PdError::oob_timedelta(err.message.clone()).from_cause(err)
        } else {
            err
        }
    })
}

fn as_neg(value: i64, neg: bool) -> i128 {
    if neg {
        -i128::from(value)
    } else {
        i128::from(value)
    }
}

/// `_check_td_ns(total, ts)`.
fn check_td_ns(total: Option<i64>, ts: &str) -> PdResult<i64> {
    total.filter(|&v| v != NAT).ok_or_else(|| {
        PdError::oob_timedelta(format!("Out of bounds nanosecond timedelta: '{ts}'"))
    })
}

/// The strings pandas reads as `NaT` (`nat_strings`).
pub fn is_nat_string(s: &str) -> bool {
    matches!(s, "NaT" | "nat" | "NAT" | "nan" | "NaN" | "NAN")
}

/// `parse_timedelta_string(ts)`: nanoseconds, `NaT` for an empty or a NaT string.
///
/// # Errors
///
/// The `ValueError`s of the parser and `OutOfBoundsTimedelta`.
pub fn parse_timedelta_string(ts: &str) -> PdResult<i64> {
    if ts.is_empty() || is_nat_string(ts) {
        return Ok(NAT);
    }
    // `int("".join(digits))` of ASCII digits, as a Python int.
    let int = |digits: &str| -> PdResult<BigInt> { Ok(eos_time::pystr::int(digits)?) };
    let signed = |value: BigInt, neg: bool| if neg { value.neg() } else { value };
    let mut neg = false;
    let mut have_dot = false;
    let mut have_value = false;
    let mut have_hhmmss = false;
    let mut current_unit: Option<char> = None;
    let mut m: i64 = 0;
    let mut result = BigInt::zero();
    let mut number = String::new();
    let mut frac = String::new();
    let mut unit = String::new();
    for c in ts.chars() {
        if c == ' ' || c == ',' || c == '+' {
        } else if c == '-' {
            if neg || have_value || have_hhmmss {
                return Err(PdError::value("only leading negative signs are allowed"));
            }
            neg = true;
        } else if c.is_ascii_digit() {
            if have_dot {
                if unit.is_empty() {
                    frac.push(c);
                } else {
                    number.push(c);
                    have_dot = false;
                }
            } else if unit.is_empty() {
                number.push(c);
            } else {
                let r = timedelta_from_spec(&number, &frac, &unit)?;
                unit.clear();
                number = c.to_string();
                frac.clear();
                result = result.add(&signed(BigInt::from(r), neg));
            }
        } else if c == ':' {
            if have_value {
                neg = false;
            }
            if number.is_empty() {
                return Err(PdError::value(format!(
                    "expecting hh:mm:ss format, received: {ts}"
                )));
            }
            match current_unit {
                None => {
                    current_unit = Some('h');
                    m = 3_600_000_000_000;
                }
                Some('h') => {
                    current_unit = Some('m');
                    m = 60_000_000_000;
                }
                Some('m') => {
                    current_unit = Some('s');
                    m = 1_000_000_000;
                }
                // A fourth field keeps the unit and the factor of the third.
                Some(_) => {}
            }
            result = result.add(&signed(int(&number)?.mul_i64(m), neg));
            have_hhmmss = true;
            unit.clear();
            number.clear();
        } else if c == '.' {
            if !number.is_empty() && current_unit.is_some() {
                if current_unit != Some('m') {
                    return Err(PdError::value("expected hh:mm:ss format before ."));
                }
                result = result.add(&signed(int(&number)?.mul_i64(1_000_000_000), neg));
                have_value = true;
                unit.clear();
                number.clear();
                frac.clear();
            }
            have_dot = true;
        } else {
            unit.push(c);
            have_value = true;
            have_dot = false;
        }
    }
    if have_dot && !unit.is_empty() {
        let r = timedelta_from_spec(&number, &frac, &unit)?;
        result = result.add(&signed(BigInt::from(r), neg));
    } else if have_dot {
        if (!number.is_empty() || !frac.is_empty()) && unit.is_empty() && current_unit.is_none() {
            return Err(PdError::value("no units specified"));
        }
        let n = u32::try_from(frac.len()).unwrap_or(u32::MAX);
        let (m, digits): (i64, String) = match n {
            1..=3 => (10_i64.pow(3 - n) * 1_000_000, frac.clone()),
            4..=6 => (10_i64.pow(6 - n) * 1000, frac.clone()),
            7..=9 => (10_i64.pow(9 - n), frac.clone()),
            _ => (1, frac.chars().take(9).collect()),
        };
        result = result.add(&signed(int(&digits)?.mul_i64(m), neg));
    } else if let Some(cu) = current_unit {
        if cu != 'm' {
            return Err(PdError::value("expected hh:mm:ss format"));
        }
        if !unit.is_empty() {
            return Err(PdError::value(format!(
                "unexpected characters, {unit}, after hh:mm:ss format, received: {ts}"
            )));
        }
        result = result.add(&signed(int(&number)?.mul_i64(1_000_000_000), neg));
    } else if !unit.is_empty() {
        if number.is_empty() {
            return Err(PdError::value("unit abbreviation w/o a number"));
        }
        let r = timedelta_from_spec(&number, &frac, &unit)?;
        result = result.add(&signed(BigInt::from(r), neg));
    } else if number.is_empty() {
        return Err(PdError::value("symbols w/o a number"));
    } else {
        if have_value {
            return Err(PdError::value("have leftover units"));
        }
        let r = timedelta_from_spec(&number, &frac, "ns")?;
        result = result.add(&signed(BigInt::from(r), neg));
    }
    check_td_ns(result.to_i64(), ts)
}

/// `parse_iso_format_string(ts)`: an ISO 8601 duration (`P1DT2H`) in nanoseconds.
///
/// # Errors
///
/// `ValueError("Invalid ISO 8601 Duration format - ...")` and `OutOfBoundsTimedelta`.
pub fn parse_iso_format_string(ts: &str) -> PdResult<i64> {
    let err_msg = || PdError::value(format!("Invalid ISO 8601 Duration format - {ts}"));
    let (sign, body) = match ts.strip_prefix('-') {
        Some(rest) => (-1_i128, rest),
        None => (1, ts),
    };
    let mut result: i128 = 0;
    let mut p = 0;
    let mut dec_unit = "ms";
    let (mut have_dot, mut have_value, mut neg) = (false, false, false);
    let mut number = String::new();
    let mut unit: Vec<String> = Vec::new();
    for c in body.chars() {
        if c.is_ascii_digit() {
            have_value = true;
            if have_dot {
                if p == 3 && dec_unit != "ns" {
                    unit.push(dec_unit.to_owned());
                    dec_unit = if dec_unit == "ms" { "us" } else { "ns" };
                    p = 0;
                }
                p += 1;
            }
            if unit.is_empty() {
                number.push(c);
            } else {
                let r = timedelta_from_spec(&number, "0", &unit.concat())?;
                result += as_neg(r, neg);
                neg = false;
                unit.clear();
                number = c.to_string();
            }
        } else if c == 'P' || c == 'T' || c == '+' {
        } else if c == '-' {
            if neg || have_value {
                return Err(err_msg());
            }
            neg = true;
        } else if matches!(c, 'W' | 'D' | 'H' | 'M') {
            if matches!(c, 'H' | 'M') && number.chars().count() > 2 {
                return Err(err_msg());
            }
            unit.push(
                match c {
                    'M' => "min",
                    'H' => "h",
                    'W' => "W",
                    _ => "D",
                }
                .to_owned(),
            );
            let r = timedelta_from_spec(&number, "0", &unit.concat())?;
            result += as_neg(r, neg);
            neg = false;
            unit.clear();
            number.clear();
        } else if c == '.' {
            if !number.is_empty() {
                result += as_neg(timedelta_from_spec(&number, "0", "s")?, neg);
                unit.clear();
                number.clear();
            }
            have_dot = true;
        } else if c == 'S' {
            if have_dot {
                if number.is_empty() || p > 3 {
                    return Err(err_msg());
                }
                for _ in p..3 {
                    number.push('0');
                }
                result += as_neg(timedelta_from_spec(&number, "0", dec_unit)?, neg);
            } else {
                result += as_neg(timedelta_from_spec(&number, "0", "s")?, neg);
            }
        } else {
            return Err(err_msg());
        }
    }
    if !have_value {
        return Err(err_msg());
    }
    check_td_ns(i64::try_from(sign * result).ok(), ts)
}

/// `needs_nano_unit(ival, item)`.
fn needs_nano_unit(ival: i64, item: &str) -> bool {
    if modulo(ival, 1000) != 0 {
        return true;
    }
    let chars: Vec<char> = item.chars().collect();
    let seven_digits = chars.windows(8).any(|w| {
        w[0] == '.'
            && w[1..]
                .iter()
                .all(|c| eos_time::pystr::decimal_value(*c).is_some())
    });
    seven_digits || item.contains("ns") || eos_time::pystr::lower(item).contains("nano")
}

/// `np.timedelta64(value, unit)` of a Python int: the value if it fits an `int64`.
fn td64(value: &BigInt) -> Option<i64> {
    value.to_i64()
}

impl Timedelta {
    /// `_timedelta_from_value_and_reso(value, reso)`.
    ///
    /// # Errors
    ///
    /// `OutOfBoundsTimedelta` for the `NaT` sentinel.
    pub fn from_value_and_reso(value: i64, reso: Reso) -> PdResult<Timedelta> {
        if value == NAT {
            return Err(PdError::oob_timedelta(format!(
                "Out of bounds {} timedelta: {value}",
                reso.attrname()
            )));
        }
        Ok(Timedelta { value, reso })
    }

    /// `pd.Timedelta(value, unit=unit)`; `None` for `NaT`.
    ///
    /// # Errors
    ///
    /// The `ValueError`s of the argument checks and of the string parser,
    /// `OutOfBoundsTimedelta`, and `TypeError` for an unknown keyword value.
    pub fn new(input: &TdInput, unit: Option<&str>) -> PdResult<Option<Timedelta>> {
        if let TdInput::Kwargs(kwargs) = input {
            if kwargs.iter().any(|(k, _)| !KWARGS.contains(&k.as_str())) || kwargs.is_empty() {
                return Err(PdError::value(
                    "cannot construct a Timedelta from the passed arguments, allowed keywords \
                     are [weeks, days, hours, minutes, seconds, milliseconds, microseconds, \
                     nanoseconds]",
                ));
            }
            return Self::from_kwargs(kwargs, unit);
        }
        disallow_ambiguous_unit(unit)?;
        match input {
            TdInput::Kwargs(_) => Ok(None),
            TdInput::Timedelta(td) => Ok(Some(td.clone())),
            TdInput::Str(s) => {
                if unit.is_some() {
                    return Err(PdError::value(
                        "unit must not be specified if the value is a str",
                    ));
                }
                let iso = s.starts_with('P') || s.starts_with("-P");
                let ival = if iso {
                    parse_iso_format_string(s)?
                } else {
                    parse_timedelta_string(s)?
                };
                if !needs_nano_unit(ival, s) {
                    return Timedelta::from_value_and_reso(floor_div(ival, 1000), Reso::Us)
                        .map(Some);
                }
                if ival == NAT {
                    return Ok(None);
                }
                Timedelta::from_value_and_reso(ival, Reso::Ns).map(Some)
            }
            TdInput::PyTimedelta(td) => {
                const TOO_LARGE: &str = "Python int too large to convert to C long";
                let us = i64::try_from(td.total_microseconds()).map_err(|_| {
                    PdError::oob_timedelta(TOO_LARGE).from_cause(PdError::overflow(TOO_LARGE))
                })?;
                Timedelta::from_value_and_reso(us, Reso::Us).map(Some)
            }
            TdInput::Null => Ok(None),
            TdInput::Int(v) => {
                if *v == NAT {
                    return Ok(None);
                }
                let unit = parse_timedelta_unit(unit)?;
                let out = if unit == "ns" { Reso::Ns } else { Reso::Us };
                let value = numeric_to_td64(Number::Int(*v), &unit, out)?;
                Timedelta::from_value_and_reso(value, out).map(Some)
            }
            TdInput::Float(f) => {
                if f.is_nan() {
                    return Ok(None);
                }
                let unit = parse_timedelta_unit(unit)?;
                if f.fract() == 0.0 {
                    #[allow(clippy::cast_precision_loss)]
                    if *f == NAT as f64 {
                        return Ok(None);
                    }
                    let out = if unit == "ns" { Reso::Ns } else { Reso::Us };
                    let Some(int) = eos_numeric::py::int(*f) else {
                        // `int(value)` leaves int64: `cast_from_unit` fails on `<int64_t>ts`.
                        let text = BigInt::from_f64(*f)?.to_str_checked()?;
                        let inner = PdError::oob_datetime(format!(
                            "cannot convert input {text} with the unit '{unit}'"
                        ))
                        .from_cause(PdError::overflow(
                            "Python int too large to convert to C long",
                        ));
                        return Err(PdError::oob_timedelta(format!(
                            "Cannot cast {text} from {unit} to '{}' without overflow.",
                            out.abbrev()
                        ))
                        .from_cause(inner));
                    };
                    let value = numeric_to_td64(Number::Int(int), &unit, out)?;
                    return Timedelta::from_value_and_reso(value, out).map(Some);
                }
                let value = numeric_to_td64(Number::Float(*f), &unit, Reso::Ns)?;
                if value == NAT {
                    return Ok(None);
                }
                Timedelta::from_value_and_reso(value, Reso::Ns).map(Some)
            }
        }
    }

    fn from_kwargs(kwargs: &[(String, PyNum)], unit: Option<&str>) -> PdResult<Option<Timedelta>> {
        let get = |name: &str| {
            kwargs
                .iter()
                .find(|(k, _)| k == name)
                .map_or_else(|| PyNum::int(0), |(_, v)| v.clone())
        };
        let kwargs_repr = || {
            let items: Vec<String> = kwargs
                .iter()
                .map(|(k, v)| format!("'{k}': {}", v.repr()))
                .collect();
            format!("{{{}}}", items.join(", "))
        };
        let wrap = |err: PdError| {
            if err.is_overflow_error() {
                PdError::oob_timedelta(format!("Cannot construct Timedelta from {}", kwargs_repr()))
                    .from_cause(err)
            } else {
                err
            }
        };
        if let Some((_, PyNum::Other(class))) =
            kwargs.iter().find(|(_, v)| matches!(v, PyNum::Other(_)))
        {
            return Err(not_number(class));
        }
        let (ns, us, ms) = (get("nanoseconds"), get("microseconds"), get("milliseconds"));
        let compute = || -> PdResult<(BigInt, BigInt)> {
            let days = get("days").add(&get("weeks").mul(&PyNum::int(7))?)?;
            let hours = days.mul(&PyNum::int(24))?.add(&get("hours"))?;
            let secs = hours
                .mul(&PyNum::int(3600))?
                .add(&get("minutes").mul(&PyNum::int(60))?)?
                .add(&get("seconds"))?;
            let seconds = secs.mul(&PyNum::int(1_000_000_000))?.to_int()?;
            let total = ns
                .to_int()?
                .add(&us.mul(&PyNum::int(1000))?.to_int()?)
                .add(&ms.mul(&PyNum::int(1_000_000))?.to_int()?)
                .add(&seconds);
            Ok((seconds, total))
        };
        let (seconds, total) = compute().map_err(wrap)?;
        let has_ns = kwargs.iter().any(|(k, _)| k == "nanoseconds");
        let (value, reso) = match td64(&total) {
            Some(v) => {
                if v == NAT {
                    (NAT, Reso::Ns)
                } else if !has_ns && modulo(v, 1000) == 0 {
                    (v / 1000, Reso::Us)
                } else {
                    (v, Reso::Ns)
                }
            }
            None => {
                let (q3, r3) = total.divmod_i64(1000);
                let (q6, r6) = total.divmod_i64(1_000_000);
                let (q9, r9) = total.divmod_i64(1_000_000_000);
                let (reso_value, reso) = if r3 != 0 {
                    (total.clone(), Reso::Ns)
                } else if r6 != 0 {
                    (q3, Reso::Us)
                } else if r9 != 0 {
                    (q6, Reso::Ms)
                } else {
                    (q9, Reso::S)
                };
                match td64(&reso_value) {
                    Some(v) => (v, reso),
                    None => {
                        return Err(PdError::oob_timedelta(format!(
                            "seconds={}, milliseconds={}, microseconds={}, nanoseconds={}",
                            seconds.to_str_checked()?,
                            ms.repr(),
                            us.repr(),
                            ns.repr()
                        ))
                        // `np.timedelta64(int, unit)` of an int beyond int64.
                        .from_cause(PdError::overflow("int too big to convert")));
                    }
                }
            }
        };
        disallow_ambiguous_unit(unit)?;
        if value == NAT {
            return Ok(None);
        }
        Timedelta::from_value_and_reso(value, reso).map(Some)
    }

    /// `Timedelta(tick)`: an offset of fixed length in its own resolution (`Day`: s).
    ///
    /// # Errors
    ///
    /// `OutOfBoundsTimedelta` where the length does not fit the resolution.
    pub fn from_offset(offset: &crate::offsets::Offset) -> PdResult<Timedelta> {
        use crate::offsets::Offset;
        match offset {
            Offset::Day(n) => {
                let value = n.checked_mul(86_400).ok_or_else(|| {
                    PdError::overflow("Python int too large to convert to C long")
                })?;
                Timedelta::from_value_and_reso(value, Reso::S)
            }
            Offset::Tick(tick, n) => {
                let reso = tick.npy().supported();
                let factor = crate::timestamp::conversion_factor(tick.npy(), reso.npy())?;
                let value = convert_tick(*n, factor).ok_or_else(|| {
                    PdError::oob_timedelta(format!(
                        "Cannot cast {} to unit={} without overflow.",
                        offset.repr(),
                        reso.abbrev()
                    ))
                    .from_cause(PdError::overflow("result would overflow"))
                })?;
                Timedelta::from_value_and_reso(value, reso)
            }
            Offset::DateOffset { .. } => Err(PdError::value(
                "Value must be Timedelta, string, integer, float, timedelta or convertible, not \
                 DateOffset",
            )),
        }
    }

    /// `_value`.
    pub fn value(&self) -> i64 {
        self.value
    }

    /// `_creso`.
    pub fn reso(&self) -> Reso {
        self.reso
    }

    /// `unit`.
    pub fn unit(&self) -> &'static str {
        self.reso.abbrev()
    }

    /// `value`: nanoseconds.
    ///
    /// # Errors
    ///
    /// `OverflowError` beyond the nanosecond range.
    pub fn value_ns(&self) -> PdResult<i64> {
        convert_reso(self.value, self.reso, Reso::Ns, false).map_err(|_| {
            PdError::overflow(format!(
                "Cannot convert Timedelta to nanoseconds without overflow. Use \
                 `.asm8.view('i8')` to cast represent Timedelta in its own unit (here, {}).",
                self.unit()
            ))
        })
    }

    /// `pandas_timedelta_to_timedeltastruct`.
    pub fn components(&self) -> Components {
        const SEC_PER_DAY: i64 = 86_400;
        let td = self.value;
        let per_sec = self.reso.per_second();
        let mut out = Components::default();
        let mut frac = if td < 0 && td % per_sec != 0 {
            td / per_sec - 1
        } else {
            td / per_sec
        };
        let negative = frac < 0;
        if frac < 0 {
            if frac % SEC_PER_DAY != 0 {
                out.days = -(frac / SEC_PER_DAY) + 1;
                frac = SEC_PER_DAY + (frac % SEC_PER_DAY);
            } else {
                frac = -frac;
            }
        }
        if frac >= SEC_PER_DAY {
            out.days += frac / SEC_PER_DAY;
            frac %= SEC_PER_DAY;
        }
        let small = |v: i64| i32::try_from(v).unwrap_or(0);
        if frac >= 3600 {
            out.hours = small(frac / 3600);
            frac -= i64::from(out.hours) * 3600;
        }
        if frac >= 60 {
            out.minutes = small(frac / 60);
            frac -= i64::from(out.minutes) * 60;
        }
        if frac >= 0 {
            out.seconds = small(frac);
        }
        if negative {
            out.days = -out.days;
        }
        if self.reso > Reso::S {
            let mut ifrac = td % per_sec;
            if ifrac < 0 {
                ifrac += per_sec;
            }
            match self.reso {
                Reso::Ms => out.milliseconds = small(ifrac),
                Reso::Us => {
                    out.milliseconds = small(ifrac / 1000);
                    out.microseconds = small(ifrac % 1000);
                }
                _ => {
                    out.milliseconds = small(ifrac / 1_000_000);
                    out.microseconds = small(ifrac % 1_000_000 / 1000);
                    out.nanoseconds = small(ifrac % 1000);
                }
            }
        }
        out
    }

    /// `days`.
    pub fn days(&self) -> i64 {
        self.components().days
    }

    /// `seconds` (of the day).
    pub fn seconds(&self) -> i64 {
        let c = self.components();
        i64::from(c.hours) * 3600 + i64::from(c.minutes) * 60 + i64::from(c.seconds)
    }

    /// `microseconds` (of the second).
    pub fn microseconds(&self) -> i64 {
        let c = self.components();
        i64::from(c.milliseconds) * 1000 + i64::from(c.microseconds)
    }

    /// `nanoseconds` (of the microsecond).
    pub fn nanoseconds(&self) -> i64 {
        i64::from(self.components().nanoseconds)
    }

    /// `total_seconds()`.
    pub fn total_seconds(&self) -> f64 {
        let pps = self.reso.per_second();
        let int_seconds = floor_div(self.value, pps);
        let residual = modulo(self.value, pps);
        #[allow(clippy::cast_precision_loss)]
        let (s, r, p) = (int_seconds as f64, residual as f64, pps as f64);
        if residual == 0 {
            return s;
        }
        let mut result = s + r / p;
        const LIMIT: i64 = 4_503_599_627_370_496;
        if -LIMIT < int_seconds && int_seconds < LIMIT {
            #[allow(clippy::cast_precision_loss)]
            let next = (int_seconds + 1) as f64;
            if result == next {
                result = next_toward(result, s);
            } else if result == s {
                result = next_toward(result, next);
            }
        }
        result
    }

    /// `to_pytimedelta()`: nanoseconds round half up to microseconds.
    ///
    /// # Errors
    ///
    /// `OverflowError("Python int too large to convert to C int")` where the days leave
    /// the C `int` of `datetime.timedelta` (`Timedelta(days=10**14)` in seconds).
    pub fn to_pytimedelta(&self) -> PdResult<TimeDelta> {
        let us = match self.reso {
            Reso::Ns => {
                let (mut us, remainder) = (floor_div(self.value, 1000), modulo(self.value, 1000));
                if remainder >= 500 {
                    us += 1;
                }
                i128::from(us)
            }
            Reso::Us => i128::from(self.value),
            Reso::Ms => i128::from(self.value) * 1000,
            Reso::S => i128::from(self.value) * 1_000_000,
        };
        Ok(TimeDelta::from_microseconds(us)?)
    }

    /// `_repr_base(format="long")`: `str(td)`.
    pub fn str(&self) -> String {
        let c = self.components();
        let sign = if c.days < 0 { " +" } else { " " };
        let mut seconds = format!("{:02}", c.seconds);
        if c.milliseconds != 0 || c.microseconds != 0 || c.nanoseconds != 0 {
            seconds.push_str(&format!(".{:03}{:03}", c.milliseconds, c.microseconds));
            if c.nanoseconds != 0 {
                seconds.push_str(&format!("{:03}", c.nanoseconds));
            }
        }
        format!(
            "{} days{sign}{:02}:{:02}:{seconds}",
            c.days, c.hours, c.minutes
        )
    }

    /// `repr(td)`.
    pub fn repr(&self) -> String {
        format!("Timedelta('{}')", self.str())
    }

    /// `isoformat()`.
    pub fn isoformat(&self) -> String {
        let c = self.components();
        let seconds = format!(
            "{}.{:03}{:03}{:03}",
            c.seconds, c.milliseconds, c.microseconds, c.nanoseconds
        );
        let seconds = seconds.trim_end_matches('0').trim_end_matches('.');
        format!("P{}DT{}H{}M{seconds}S", c.days, c.hours, c.minutes)
    }

    /// `_as_creso(reso, round_ok)`.
    ///
    /// # Errors
    ///
    /// `OutOfBoundsTimedelta` beyond the range of the resolution, `ValueError` for a
    /// lossy conversion without `round_ok`.
    pub fn as_reso(&self, reso: Reso, round_ok: bool) -> PdResult<Timedelta> {
        if reso == self.reso {
            return Ok(self.clone());
        }
        let value = convert_reso(self.value, self.reso, reso, round_ok).map_err(|err| {
            if err.is_overflow_error() {
                PdError::oob_timedelta(format!(
                    "Cannot cast {} to unit='{}' without overflow.",
                    self.str(),
                    reso.abbrev()
                ))
                .from_cause(err)
            } else {
                err
            }
        })?;
        Timedelta::from_value_and_reso(value, reso)
    }

    /// `as_unit(unit, round_ok)`.
    ///
    /// # Errors
    ///
    /// The errors of [`datetime64_unit`](crate::unit::datetime64_unit) (numpy's
    /// `m8[{unit}]`), the `ValueError`s of `convert_reso` (months and years, the generic
    /// unit, a lossy conversion without `round_ok`), `OutOfBoundsTimedelta` past `int64`,
    /// and `NotImplementedError` for a unit other than s, ms, us and ns, after the
    /// conversion.
    pub fn as_unit(&self, unit: &str, round_ok: bool) -> PdResult<Timedelta> {
        let npy = crate::unit::datetime64_unit(unit)?;
        if npy == self.reso.npy() {
            return Ok(self.clone());
        }
        let value = crate::timestamp::convert_to_npy(self.value, self.reso, npy, round_ok)
            .map_err(|err| {
                if err.is_overflow_error() {
                    PdError::oob_timedelta(format!(
                        "Cannot cast {} to unit='{}' without overflow.",
                        self.str(),
                        npy.abbrev()
                    ))
                    .from_cause(err)
                } else {
                    err
                }
            })?;
        match Reso::ALL.iter().find(|r| r.npy() == npy) {
            Some(&reso) => Timedelta::from_value_and_reso(value, reso),
            None => Err(PdError::not_implemented(
                "Only resolutions 's', 'ms', 'us', 'ns' are supported.",
            )),
        }
    }

    /// Both operands in the finer resolution (`round_ok`).
    fn matched(&self, other: &Timedelta) -> PdResult<(Timedelta, Timedelta)> {
        Ok(if self.reso < other.reso {
            (self.as_reso(other.reso, true)?, other.clone())
        } else if self.reso > other.reso {
            (self.clone(), other.as_reso(self.reso, true)?)
        } else {
            (self.clone(), other.clone())
        })
    }

    fn from_wide(value: i128, reso: Reso) -> PdResult<Timedelta> {
        let value = i64::try_from(value)
            .map_err(|_| PdError::overflow("Python int too large to convert to C long"))?;
        Timedelta::from_value_and_reso(value, reso)
    }

    /// `self + other`.
    ///
    /// # Errors
    ///
    /// `OverflowError` past `int64`, `OutOfBoundsTimedelta` on the `NaT` sentinel.
    pub fn add(&self, other: &Timedelta) -> PdResult<Timedelta> {
        let (a, b) = self.matched(other)?;
        Timedelta::from_wide(i128::from(a.value) + i128::from(b.value), a.reso)
    }

    /// `self - other`.
    ///
    /// # Errors
    ///
    /// See [`add`](Self::add).
    pub fn sub(&self, other: &Timedelta) -> PdResult<Timedelta> {
        let (a, b) = self.matched(other)?;
        Timedelta::from_wide(i128::from(a.value) - i128::from(b.value), a.reso)
    }

    /// `-self`.
    ///
    /// # Errors
    ///
    /// `OverflowError` for the most negative value (its negation leaves `int64`).
    pub fn neg(&self) -> PdResult<Timedelta> {
        Timedelta::from_wide(-i128::from(self.value), self.reso)
    }

    /// `abs(self)`.
    ///
    /// # Errors
    ///
    /// See [`neg`](Self::neg).
    pub fn abs(&self) -> PdResult<Timedelta> {
        Timedelta::from_wide(i128::from(self.value).abs(), self.reso)
    }

    /// `self * other` for an int or a float; `None` (`NaT`) for NaN and for infinity
    /// times a zero timedelta.
    ///
    /// # Errors
    ///
    /// `OutOfBoundsTimedelta` where the product leaves `int64` or is the `NaT` sentinel.
    pub fn mul(&self, other: Number) -> PdResult<Option<Timedelta>> {
        let int_overflow = || {
            PdError::oob_timedelta("Overflow in int64 multiplication").from_cause(
                PdError::overflow("Python int too large to convert to C long"),
            )
        };
        let product = match other {
            Number::Float(f) if f.is_nan() => return Ok(None),
            Number::Float(f) if f.is_infinite() && self.value == 0 => return Ok(None),
            Number::Int(i) => i.checked_mul(self.value).ok_or_else(int_overflow)?,
            // `_exact_if_integral`: a whole float other than zero multiplies as an int.
            Number::Float(f) if f != 0.0 && f.fract() == 0.0 => match eos_numeric::py::int(f) {
                Some(i) => i.checked_mul(self.value).ok_or_else(int_overflow)?,
                None if self.value == 0 => 0,
                None => return Err(int_overflow()),
            },
            Number::Float(f) => {
                #[allow(clippy::cast_precision_loss)]
                let p = f * self.value as f64;
                eos_numeric::py::int(p).ok_or_else(|| {
                    PdError::oob_timedelta("Overflow in timedelta multiplication")
                        .from_cause(float_to_int_error(p))
                })?
            }
        };
        Timedelta::from_value_and_reso(product, self.reso).map(Some)
    }

    /// `self / other` for a timedelta (`other` `None`: `NaT`, giving NaN).
    ///
    /// # Errors
    ///
    /// `ZeroDivisionError` for a zero divisor, and the errors of the unit matching.
    pub fn truediv(&self, other: Option<&Timedelta>) -> PdResult<f64> {
        let Some(other) = other else {
            return Ok(f64::NAN);
        };
        let (a, b) = self.matched(other)?;
        if b.value == 0 {
            return Err(PdError::new("ZeroDivisionError", "float division by zero"));
        }
        #[allow(clippy::cast_precision_loss)]
        let (x, y) = (a.value as f64, b.value as f64);
        Ok(x / y)
    }

    /// `self / other` for an int or a float: truncated toward zero; `None` (`NaT`) for NaN.
    ///
    /// # Errors
    ///
    /// `ZeroDivisionError`, and `OutOfBoundsTimedelta` where the quotient leaves `int64`
    /// or is the `NaT` sentinel.
    pub fn div_number(&self, other: Number) -> PdResult<Option<Timedelta>> {
        let n = i128::from(self.value);
        let int_quotient = |d: i128| -> PdResult<i64> {
            if d == 0 {
                return Err(PdError::new(
                    "ZeroDivisionError",
                    "integer division or modulo by zero",
                ));
            }
            let mut q = py_floordiv(n, d);
            if q < 0 && py_mod(n, d) != 0 {
                q += 1;
            }
            i64::try_from(q)
                .map_err(|_| PdError::overflow("Python int too large to convert to C long"))
        };
        let value = match other {
            Number::Float(f) if f.is_nan() => return Ok(None),
            Number::Int(i) => int_quotient(i128::from(i))?,
            Number::Float(f) if f != 0.0 && f.fract() == 0.0 => match eos_numeric::py::int(f) {
                Some(i) => int_quotient(i128::from(i))?,
                // The divisor is larger than any int64: the quotient truncates to zero.
                None => 0,
            },
            Number::Float(f) => {
                if f == 0.0 {
                    return Err(PdError::new("ZeroDivisionError", "float division by zero"));
                }
                #[allow(clippy::cast_precision_loss)]
                let q = self.value as f64 / f;
                eos_numeric::py::int(q).ok_or_else(|| {
                    PdError::oob_timedelta("Overflow in timedelta division")
                        .from_cause(float_to_int_error(q))
                })?
            }
        };
        Timedelta::from_value_and_reso(value, self.reso).map(Some)
    }

    /// `self // other` for a timedelta: a Python int (`other` `None`: `NaT`, giving NaN).
    ///
    /// # Errors
    ///
    /// `ZeroDivisionError` for a zero divisor, and the errors of the unit matching.
    pub fn floordiv(&self, other: Option<&Timedelta>) -> PdResult<Option<i128>> {
        let Some(other) = other else {
            return Ok(None);
        };
        let (a, b) = self.matched(other)?;
        if b.value == 0 {
            return Err(PdError::new(
                "ZeroDivisionError",
                "integer division or modulo by zero",
            ));
        }
        Ok(Some(py_floordiv(i128::from(a.value), i128::from(b.value))))
    }

    /// `self // other` for an int or a float; `None` (`NaT`) for NaN.
    ///
    /// # Errors
    ///
    /// `ZeroDivisionError`, and `OutOfBoundsTimedelta` where the quotient leaves `int64`
    /// or is the `NaT` sentinel.
    pub fn floordiv_number(&self, other: Number) -> PdResult<Option<Timedelta>> {
        let n = i128::from(self.value);
        let overflow = |cause: PdError| {
            PdError::oob_timedelta("Overflow in timedelta division").from_cause(cause)
        };
        let int_quotient = |d: i128| -> PdResult<i64> {
            if d == 0 {
                return Err(PdError::new(
                    "ZeroDivisionError",
                    "integer division or modulo by zero",
                ));
            }
            i64::try_from(py_floordiv(n, d)).map_err(|_| {
                overflow(PdError::overflow(
                    "Python int too large to convert to C long",
                ))
            })
        };
        let value = match other {
            Number::Float(f) if f.is_nan() => return Ok(None),
            Number::Int(i) => int_quotient(i128::from(i))?,
            Number::Float(f) if f != 0.0 && f.fract() == 0.0 => match eos_numeric::py::int(f) {
                Some(i) => int_quotient(i128::from(i))?,
                // `n // d` with `|d| > |n|`: zero, or -1 for operands of opposite signs.
                None if self.value == 0 || (self.value < 0) == (f < 0.0) => 0,
                None => -1,
            },
            Number::Float(f) => {
                if f == 0.0 {
                    return Err(PdError::new(
                        "ZeroDivisionError",
                        "float floor division by zero",
                    ));
                }
                #[allow(clippy::cast_precision_loss)]
                let q = float_floordiv(self.value as f64, f);
                eos_numeric::py::int(q).ok_or_else(|| overflow(float_to_int_error(q)))?
            }
        };
        Timedelta::from_value_and_reso(value, self.reso).map(Some)
    }

    /// The elapsed time in nanoseconds, exact in every unit.
    pub fn total_nanoseconds(&self) -> i128 {
        i128::from(self.value) * i128::from(self.reso.nanos_per_unit())
    }

    /// `self <op> other` (`other` `None`: `NaT`).
    pub fn compare(&self, other: Option<&Timedelta>, op: CmpOp) -> bool {
        let Some(other) = other else {
            return op == CmpOp::Ne;
        };
        if self.reso == other.reso {
            return op.holds(self.value.cmp(&other.value));
        }
        let a = Dts::from_value(self.value, self.reso);
        let b = Dts::from_value(other.value, other.reso);
        op.holds(a.cmp(&b))
    }

    /// The key of `hash(td)`: two timedeltas hash alike if and only if their keys are equal.
    pub fn hash_key(&self) -> TdHashKey {
        if self.reso == Reso::Ns && modulo(self.value, 1000) != 0 {
            return TdHashKey::Int(int_hash(self.value));
        }
        let in_bounds = (-999_999_999..=999_999_999).contains(&self.days());
        if in_bounds && matches!(self.reso, Reso::Ns | Reso::Us) {
            return TdHashKey::Delta(self.days(), self.seconds(), self.microseconds());
        }
        let finer = match self.reso {
            Reso::S => Reso::Ms,
            Reso::Ms => Reso::Us,
            _ => Reso::Ns,
        };
        match self.as_reso(finer, true) {
            Ok(td) if finer != self.reso => td.hash_key(),
            _ => TdHashKey::Int(int_hash(self.value)),
        }
    }

    /// `_round(freq, mode)`: `floor`, `ceil` and `round` to an offset of fixed length.
    ///
    /// # Errors
    ///
    /// The errors of `to_offset` and `get_unit_for_round`, `ValueError` for a frequency of
    /// length zero, `OutOfBoundsTimedelta` where the result overflows.
    pub fn round_to(
        &self,
        freq: &crate::offsets::Offset,
        freq_text: &str,
        mode: RoundTo,
    ) -> PdResult<Timedelta> {
        let nanos = crate::offsets::unit_for_round(freq, self.reso)?;
        if nanos == 0 {
            if freq.nanos()? == 0 {
                return Err(PdError::value("Division by zero in rounding"));
            }
            return Ok(self.clone());
        }
        let result = round_nsint64(self.value, mode, nanos).map_err(|err| {
            PdError::oob_timedelta(format!(
                "Cannot round {} to freq={freq_text} without overflow",
                self.str()
            ))
            .from_cause(err)
        })?;
        Timedelta::from_value_and_reso(result, self.reso)
    }

    /// `delta_to_nanoseconds(self, reso, round_ok=True)`: the value in another resolution.
    ///
    /// # Errors
    ///
    /// `OutOfBoundsTimedelta` beyond `int64`.
    pub fn to_reso_value(&self, reso: Reso) -> PdResult<i64> {
        convert_reso(self.value, self.reso, reso, true).map_err(|err| {
            PdError::oob_timedelta(format!(
                "Cannot cast {} to unit={} without overflow.",
                self.str(),
                reso.abbrev()
            ))
            .from_cause(err)
        })
    }
}

/// What `hash()` of a timedelta is computed from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TdHashKey {
    /// `hash(self._value)`.
    Int(i64),
    /// `timedelta.__hash__`: days, seconds and microseconds.
    Delta(i64, i64, i64),
}

/// `n * factor` for a tick, `None` past `int64`.
fn convert_tick(n: i64, factor: i64) -> Option<i64> {
    n.checked_mul(factor)
}

/// The error of `int(x)` for a float outside the `int64` range.
fn float_to_int_error(x: f64) -> PdError {
    if x.is_infinite() {
        PdError::overflow("cannot convert float infinity to integer")
    } else if x.is_nan() {
        PdError::value("cannot convert float NaN to integer")
    } else {
        PdError::overflow("Python int too large to convert to C long")
    }
}

/// Python's `//` of floats (`float_floor_div`), `w != 0`.
fn float_floordiv(v: f64, w: f64) -> f64 {
    let mut m = v % w;
    let mut div = (v - m) / w;
    if m != 0.0 && (w < 0.0) != (m < 0.0) {
        m += w;
        div -= 1.0;
    }
    let _ = m;
    if div != 0.0 {
        let mut floordiv = div.floor();
        if div - floordiv > 0.5 {
            floordiv += 1.0;
        }
        floordiv
    } else {
        (0.0_f64).copysign(v / w)
    }
}

/// Python's `//` of ints.
fn py_floordiv(n: i128, d: i128) -> i128 {
    let q = n / d;
    if (n % d != 0) && ((n < 0) != (d < 0)) {
        q - 1
    } else {
        q
    }
}

/// Python's `%` of ints.
fn py_mod(n: i128, d: i128) -> i128 {
    n - py_floordiv(n, d) * d
}

/// `nextafter(x, toward)`.
fn next_toward(x: f64, toward: f64) -> f64 {
    if x == toward || x.is_nan() || toward.is_nan() {
        return x;
    }
    if x == 0.0 {
        return if toward > 0.0 {
            f64::from_bits(1)
        } else {
            -f64::from_bits(1)
        };
    }
    let bits = x.to_bits();
    let up = (toward > x) == (x > 0.0);
    f64::from_bits(if up { bits + 1 } else { bits - 1 })
}

/// `_numeric_to_td64ns(item, unit, out_reso)`.
fn numeric_to_td64(item: Number, unit: &str, out: Reso) -> PdResult<i64> {
    if let Number::Int(NAT) = item {
        return Ok(NAT);
    }
    cast_from_unit(item, Some(unit), out).map_err(|err| {
        if err.class == "OutOfBoundsDatetime" {
            let text = match item {
                Number::Int(i) => i.to_string(),
                Number::Float(f) => eos_numeric::pyfmt::float_repr(f),
            };
            PdError::oob_timedelta(format!(
                "Cannot cast {text} from {unit} to '{}' without overflow.",
                out.abbrev()
            ))
            .from_cause(err)
        } else {
            err
        }
    })
}

impl NpyUnit {
    /// Whether the unit is one of the ticks (`h` to `ns`).
    pub fn is_tick(self) -> bool {
        (NpyUnit::Hour..=NpyUnit::Nano).contains(&self)
    }
}

impl PartialEq for Timedelta {
    fn eq(&self, other: &Self) -> bool {
        self.total_nanoseconds() == other.total_nanoseconds()
    }
}

impl Eq for Timedelta {}

impl Hash for Timedelta {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.total_nanoseconds().hash(state);
    }
}

impl Ord for Timedelta {
    fn cmp(&self, other: &Self) -> Ordering {
        self.total_nanoseconds().cmp(&other.total_nanoseconds())
    }
}

impl PartialOrd for Timedelta {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
