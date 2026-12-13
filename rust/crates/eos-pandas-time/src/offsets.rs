//! The date offsets EOS uses (`offsets.pyx`): the ticks `Hour` to `Nano`, `Day` and
//! `DateOffset(days=n)`, and `to_offset` for frequency strings.
//!
//! Every other offset class (`MonthEnd`, `BusinessDay`, ...) is not ported: `to_offset`
//! returns a `NotImplementedError` for its names, which pandas would accept.

use std::hash::{Hash, Hasher};

use eos_time::pyint::BigInt;
use eos_time::pystr;
use eos_time::timedelta::{Num, TimeDelta};

use crate::error::{PdError, PdResult};
use crate::timedelta::{PyNum, TdInput, Timedelta};
use crate::timestamp::{CmpOp, Timestamp};
use crate::unit::{NpyUnit, Reso};
use crate::zone::{Ambiguous, Nonexistent, TzArg};

const TOO_LARGE: &str = "Python int too large to convert to C long";

/// The tick classes, coarse to fine.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TickUnit {
    /// `Hour` (`h`).
    Hour,
    /// `Minute` (`min`).
    Minute,
    /// `Second` (`s`).
    Second,
    /// `Milli` (`ms`).
    Milli,
    /// `Micro` (`us`).
    Micro,
    /// `Nano` (`ns`).
    Nano,
}

impl TickUnit {
    /// The class name.
    pub fn name(self) -> &'static str {
        match self {
            TickUnit::Hour => "Hour",
            TickUnit::Minute => "Minute",
            TickUnit::Second => "Second",
            TickUnit::Milli => "Milli",
            TickUnit::Micro => "Micro",
            TickUnit::Nano => "Nano",
        }
    }

    /// `_prefix`.
    pub fn prefix(self) -> &'static str {
        match self {
            TickUnit::Hour => "h",
            TickUnit::Minute => "min",
            TickUnit::Second => "s",
            TickUnit::Milli => "ms",
            TickUnit::Micro => "us",
            TickUnit::Nano => "ns",
        }
    }

    /// `_nanos_inc`.
    pub fn nanos_inc(self) -> i64 {
        match self {
            TickUnit::Hour => 3_600_000_000_000,
            TickUnit::Minute => 60_000_000_000,
            TickUnit::Second => 1_000_000_000,
            TickUnit::Milli => 1_000_000,
            TickUnit::Micro => 1000,
            TickUnit::Nano => 1,
        }
    }

    /// `_creso`.
    pub fn npy(self) -> NpyUnit {
        match self {
            TickUnit::Hour => NpyUnit::Hour,
            TickUnit::Minute => NpyUnit::Minute,
            TickUnit::Second => NpyUnit::Second,
            TickUnit::Milli => NpyUnit::Milli,
            TickUnit::Micro => NpyUnit::Micro,
            TickUnit::Nano => NpyUnit::Nano,
        }
    }

    /// `_next_higher_resolution`: the finer class and its factor.
    fn finer(self) -> Option<(TickUnit, i64)> {
        Some(match self {
            TickUnit::Hour => (TickUnit::Minute, 60),
            TickUnit::Minute => (TickUnit::Second, 60),
            TickUnit::Second => (TickUnit::Milli, 1000),
            TickUnit::Milli => (TickUnit::Micro, 1000),
            TickUnit::Micro => (TickUnit::Nano, 1000),
            TickUnit::Nano => return None,
        })
    }

    /// The tick of a name of `_tick_klass_factor` and its factor (`D`: 24 hours).
    fn of_name(name: &str) -> Option<(TickUnit, i64)> {
        Some(match name {
            "D" => (TickUnit::Hour, 24),
            "h" => (TickUnit::Hour, 1),
            "min" => (TickUnit::Minute, 1),
            "s" => (TickUnit::Second, 1),
            "ms" => (TickUnit::Milli, 1),
            "us" => (TickUnit::Micro, 1),
            "ns" => (TickUnit::Nano, 1),
            _ => return None,
        })
    }
}

/// An offset: a tick, `Day` or `DateOffset(n, days=days)`.
///
/// `==` follows pandas for ticks whose `Timedelta` exists: ticks are equal by their
/// length (`Hour(1) == Minute(60)`), `Day` by `n` and `DateOffset` by `n` and `days`; a
/// `Day` equals no tick (`Day(1) != Hour(24)`) and no `DateOffset`. It never fails: it
/// compares the length of a tick as an `i128` of nanoseconds, also for a tick whose
/// conversion to `Timedelta` overflows (`Hour(4 * 10**18)`, `Nano(-2**63)`), where
/// Python's `==` raises `OutOfBoundsTimedelta`. Python's `==` of any two operands is the
/// fallible [`crate::scalar::compare`]. [`Hash`] agrees with `==`; Python's `hash()` does
/// not for ticks of different classes (`hash(Hour(1)) != hash(Minute(60))`).
#[derive(Clone, Debug)]
pub enum Offset {
    /// `Hour(n)` ... `Nano(n)`.
    Tick(TickUnit, i64),
    /// `Day(n)`: a calendar day, in wall time.
    Day(i64),
    /// `DateOffset(n, days=days)`: a `relativedelta(days=days)`.
    DateOffset {
        /// `n`.
        n: i64,
        /// `days`.
        days: i64,
    },
}

/// `BaseOffset._n = n`: an int that leaves `int64` raises.
pub(crate) fn offset_n(n: &BigInt) -> PdResult<i64> {
    n.to_i64().ok_or_else(|| PdError::overflow(TOO_LARGE))
}

impl Offset {
    /// `n`.
    pub fn n(&self) -> i64 {
        match self {
            Offset::Tick(_, n) | Offset::Day(n) | Offset::DateOffset { n, .. } => *n,
        }
    }

    fn with_n(&self, n: i64) -> Offset {
        match self {
            Offset::Tick(unit, _) => Offset::Tick(*unit, n),
            Offset::Day(_) => Offset::Day(n),
            Offset::DateOffset { days, .. } => Offset::DateOffset { n, days: *days },
        }
    }

    /// `repr(offset)` (and `str(offset)`).
    pub fn repr(&self) -> String {
        let n = self.n();
        let name = match self {
            Offset::Tick(unit, _) => unit.name(),
            Offset::Day(_) => "Day",
            Offset::DateOffset { .. } => "DateOffset",
        };
        let plural = if n.unsigned_abs() != 1 { "s" } else { "" };
        let n_str = if n == 1 {
            String::new()
        } else {
            format!("{n} * ")
        };
        let attrs = match self {
            Offset::DateOffset { days, .. } => format!(": days={days}"),
            _ => String::new(),
        };
        format!("<{n_str}{name}{plural}{attrs}>")
    }

    /// `freqstr`.
    pub fn freqstr(&self) -> String {
        let code = match self {
            Offset::Tick(unit, _) => unit.prefix(),
            Offset::Day(_) => "D",
            Offset::DateOffset { .. } => return self.repr(),
        };
        if self.n() == 1 {
            code.to_owned()
        } else {
            format!("{}{code}", self.n())
        }
    }

    /// The length of a tick in nanoseconds (0 for the other offsets).
    fn tick_nanos(&self) -> i128 {
        match self {
            Offset::Tick(unit, n) => i128::from(*n) * i128::from(unit.nanos_inc()),
            _ => 0,
        }
    }

    /// `nanos`.
    ///
    /// # Errors
    ///
    /// `ValueError` for `DateOffset` (not of fixed length). The product is a Python int
    /// (`_nanos_inc` is a class attribute), so it never overflows.
    pub fn nanos(&self) -> PdResult<i128> {
        let inc = match self {
            Offset::Tick(unit, _) => unit.nanos_inc(),
            Offset::Day(_) => 86_400_000_000_000,
            Offset::DateOffset { .. } => {
                return Err(PdError::value(format!(
                    "{} is a non-fixed frequency",
                    self.repr()
                )));
            }
        };
        Ok(i128::from(self.n()) * i128::from(inc))
    }

    /// `offset * k` for an int.
    ///
    /// # Errors
    ///
    /// `OverflowError` where `n * k` leaves `int64`.
    pub fn mul_int(&self, k: i64) -> PdResult<Offset> {
        let n = BigInt::from(self.n()).mul(&BigInt::from(k));
        Ok(self.with_n(offset_n(&n)?))
    }

    /// `-offset`.
    ///
    /// # Errors
    ///
    /// `OverflowError` for the most negative `n`.
    pub fn neg(&self) -> PdResult<Offset> {
        self.mul_int(-1)
    }

    /// `tick * x` for a float (`Tick.__mul__`): the coarsest tick that takes the product
    /// as a whole number.
    ///
    /// # Errors
    ///
    /// `ValueError` where no tick does, `OverflowError` past `int64`, and
    /// `NotImplementedError` for an offset other than a tick.
    pub fn mul_float(&self, x: f64) -> PdResult<Offset> {
        let Offset::Tick(mut unit, mut n) = *self else {
            return Err(PdError::not_implemented(
                "multiplying an offset other than a tick by a float is not ported",
            ));
        };
        loop {
            #[allow(clippy::cast_precision_loss)]
            let product = x * n as f64;
            let frac = eos_numeric::py::modulo(product, 1.0).unwrap_or(f64::NAN);
            // `np.isclose(product % 1, 0)`: atol 1e-8 (rtol times |0| adds nothing).
            if frac.abs() <= 1e-8 {
                let whole = BigInt::from_f64(product)?;
                return Ok(Offset::Tick(unit, offset_n(&whole)?));
            }
            let Some((finer, factor)) = unit.finer() else {
                return Err(PdError::value(
                    "Could not convert to integer offset at any resolution",
                ));
            };
            // `Minute(self._n * 60)`: a C product of `int64` values, which wraps.
            unit = finer;
            n = n.wrapping_mul(factor);
        }
    }

    /// `Timedelta(tick)` (`_as_pd_timedelta`), and `Timedelta(days=n)` for `Day`.
    pub(crate) fn as_timedelta(&self) -> PdResult<Timedelta> {
        match self {
            Offset::Day(n) => Timedelta::new(
                &TdInput::Kwargs(vec![("days".to_owned(), PyNum::int(*n))]),
                None,
            )?
            .ok_or_else(|| PdError::oob_timedelta("Day offset is NaT")),
            _ => Timedelta::from_offset(self),
        }
    }

    /// `self + other` for two ticks (`Tick.__add__`).
    pub(crate) fn add_tick(&self, other: &Offset) -> PdResult<Offset> {
        match (self, other) {
            (Offset::Tick(a, n), Offset::Tick(b, m)) if a == b => {
                let sum = BigInt::from(*n).add(&BigInt::from(*m));
                Ok(Offset::Tick(*a, offset_n(&sum)?))
            }
            (Offset::Tick(..), Offset::Tick(..)) => {
                delta_to_tick(&self.as_timedelta()?.add(&other.as_timedelta()?)?)
            }
            _ => Err(PdError::not_implemented(
                "adding offsets other than ticks is not ported",
            )),
        }
    }

    /// `timestamp + self` (`_add_datetime`, `None`: `NaT`).
    ///
    /// # Errors
    ///
    /// Ticks: the errors of `Timestamp + Timedelta`. `Day`: those of the wall time
    /// arithmetic and of `tz_localize` (a day that lands on a nonexistent or ambiguous
    /// wall time raises). `DateOffset`: `ValueError` outside the years 1 to 9999 and
    /// `OverflowError` past them, as `datetime + relativedelta` raises.
    pub fn add_to(&self, ts: Option<&Timestamp>) -> PdResult<Option<Timestamp>> {
        let Some(ts) = ts else {
            return Ok(None);
        };
        match self {
            Offset::Tick(..) => ts.add_timedelta(&self.as_timedelta()?),
            Offset::Day(n) => {
                let tz = ts.tz().cloned();
                let wall = ts.localize(&TzArg::None, &Ambiguous::Raise, &Nonexistent::Raise)?;
                let Some(wall) = wall else { return Ok(None) };
                // `other + np.timedelta64(n, "D")`: `Timedelta` of a day count, in seconds.
                // `np.timedelta64(NPY_NAT, "D")` is `NaT`, which `Timestamp.__add__`
                // converts to `NaT` and then asks for its `_creso`.
                if *n == crate::unit::NAT {
                    return Err(PdError::new(
                        "AttributeError",
                        "'NaTType' object has no attribute '_creso'",
                    ));
                }
                let delta = Timedelta::from_value_and_reso(
                    n.checked_mul(86_400).ok_or_else(|| {
                        PdError::oob_timedelta(format!("{n} days"))
                            .from_cause(PdError::overflow("result would overflow"))
                    })?,
                    Reso::S,
                )?;
                let Some(result) = wall.add_timedelta(&delta)? else {
                    return Ok(None);
                };
                let result = keep_unit(result, ts.unit())?;
                let tz_arg = tz.map_or(TzArg::None, TzArg::Zone);
                result.localize(&tz_arg, &Ambiguous::Raise, &Nonexistent::Raise)
            }
            Offset::DateOffset { n, days } => {
                let (naive, _fold, tz) = ts.to_pydatetime()?;
                // `relativedelta(days=days) * n`: `int(days * float(n))`.
                #[allow(clippy::cast_precision_loss)]
                let scaled = BigInt::from_f64(*days as f64 * *n as f64)?;
                let delta = TimeDelta::with_big_days(
                    &scaled,
                    Num::ZERO,
                    Num::ZERO,
                    Num::ZERO,
                    Num::ZERO,
                    Num::ZERO,
                    Num::ZERO,
                )?;
                let shifted = naive.add(&delta)?;
                let nanos = ts.nanosecond();
                let result = if nanos == 0 {
                    // `localize_pydatetime`: `replace(tzinfo=tz)`, fold 0 after the addition.
                    Timestamp::from_naive(shifted, 0, tz.as_ref())?
                } else {
                    // `Timedelta(nanoseconds=...) + other`, then `tz_localize(tz)`.
                    let nano_td = Timedelta::from_value_and_reso(i64::from(nanos), Reso::Ns)?;
                    let sum = match Timestamp::from_naive(shifted, 0, None)? {
                        Some(naive_ts) => naive_ts.add_timedelta(&nano_td)?,
                        None => None,
                    };
                    match (sum, &tz) {
                        (Some(sum), Some(zone)) => sum.localize(
                            &TzArg::Zone(zone.clone()),
                            &Ambiguous::Raise,
                            &Nonexistent::Raise,
                        )?,
                        (sum, _) => sum,
                    }
                };
                let Some(result) = result else {
                    return Ok(None);
                };
                let result = keep_unit(result, ts.unit())?;
                Ok(Some(result))
            }
        }
    }

    /// `timestamp - self`: `timestamp + (-self)` (`__rsub__`).
    ///
    /// # Errors
    ///
    /// As [`add_to`](Self::add_to), and `OverflowError` for the most negative `n`.
    pub fn subtract_from(&self, ts: Option<&Timestamp>) -> PdResult<Option<Timestamp>> {
        self.neg()?.add_to(ts)
    }
}

/// `result2 = result.as_unit(other.unit); if result == result2: result = result2`.
fn keep_unit(result: Timestamp, unit: &str) -> PdResult<Timestamp> {
    let other = result.as_unit(unit, true)?;
    Ok(if result.compare(Some(&other), CmpOp::Eq)? {
        other
    } else {
        result
    })
}

/// `delta_to_tick(delta)`.
///
/// # Errors
///
/// `OutOfBoundsTimedelta` where a sub-second timedelta does not fit nanoseconds, and
/// `OverflowError` for a count beyond `int64`.
pub fn delta_to_tick(delta: &Timedelta) -> PdResult<Offset> {
    if delta.microseconds() == 0 && delta.nanoseconds() == 0 {
        let seconds = i128::from(delta.days()) * 86_400 + i128::from(delta.seconds());
        let tick = |unit: TickUnit, divisor: i128| -> PdResult<Offset> {
            // `Hour(seconds / 3600)`: a float quotient, then `int()`.
            #[allow(clippy::cast_precision_loss)]
            let q = seconds as f64 / divisor as f64;
            Ok(Offset::Tick(unit, offset_n(&BigInt::from_f64(q)?)?))
        };
        return if seconds % 3600 == 0 {
            tick(TickUnit::Hour, 3600)
        } else if seconds % 60 == 0 {
            tick(TickUnit::Minute, 60)
        } else {
            Ok(Offset::Tick(
                TickUnit::Second,
                i64::try_from(seconds).map_err(|_| PdError::overflow(TOO_LARGE))?,
            ))
        };
    }
    let nanos = delta.to_reso_value(Reso::Ns)?;
    Ok(if nanos % 1_000_000 == 0 {
        Offset::Tick(TickUnit::Milli, nanos / 1_000_000)
    } else if nanos % 1000 == 0 {
        Offset::Tick(TickUnit::Micro, nanos / 1000)
    } else {
        Offset::Tick(TickUnit::Nano, nanos)
    })
}

/// `get_unit_for_round(freq, creso)`: the frequency in units of `reso`, 0 where one
/// unit of `reso` is a whole number of frequencies.
///
/// # Errors
///
/// `ValueError` for a frequency not of fixed length and for one that does not divide a
/// unit, and the overflow errors of the conversions.
pub fn unit_for_round(freq: &Offset, reso: Reso) -> PdResult<i64> {
    if !matches!(freq, Offset::Day(_)) {
        freq.nanos()?;
    }
    let td = freq.as_timedelta()?;
    if td.reso() > reso {
        let factor = crate::unit::convert_reso(1, reso, td.reso(), false)?;
        if td.value() % factor != 0 {
            if factor % td.value() == 0 {
                return Ok(0);
            }
            return Err(PdError::value(format!(
                "freq={} is incompatible with unit={}. Use a lower freq or a higher unit \
                 instead.",
                freq.repr(),
                reso.abbrev()
            )));
        }
    }
    td.to_reso_value(reso)
}

/// One match of `opattern` in a frequency string: its span, the stride and the name.
struct Segment {
    start: usize,
    end: usize,
    stride: String,
    name: String,
}

fn is_digit(c: char) -> bool {
    pystr::decimal_value(c).is_some()
}

/// `opattern.match(chars, pos)`:
/// `([+\-]?\d*|[+\-]?\d*\.\d*)\s*([A-Za-z]+([\-][\dA-Za-z\-]+)?)`.
fn match_at(chars: &[char], pos: usize) -> Option<Segment> {
    let digits_from = |mut i: usize| {
        while i < chars.len() && is_digit(chars[i]) {
            i += 1;
        }
        i
    };
    let mut i = pos;
    if i < chars.len() && (chars[i] == '+' || chars[i] == '-') {
        i += 1;
    }
    let after_int = digits_from(i);
    let name_at = |stride_end: usize| -> Option<(usize, usize)> {
        let mut j = stride_end;
        while j < chars.len() && pystr::is_space(chars[j]) {
            j += 1;
        }
        let name_start = j;
        while j < chars.len() && chars[j].is_ascii_alphabetic() {
            j += 1;
        }
        if j == name_start {
            return None;
        }
        if j + 1 < chars.len()
            && chars[j] == '-'
            && (is_digit(chars[j + 1]) || chars[j + 1].is_ascii_alphabetic() || chars[j + 1] == '-')
        {
            j += 1;
            while j < chars.len()
                && (is_digit(chars[j]) || chars[j].is_ascii_alphabetic() || chars[j] == '-')
            {
                j += 1;
            }
        }
        Some((name_start, j))
    };
    // The first alternative, then the one with a decimal point.
    let (stride_end, (name_start, end)) = match name_at(after_int) {
        Some(found) => (after_int, found),
        None => {
            if after_int < chars.len() && chars[after_int] == '.' {
                let after_frac = digits_from(after_int + 1);
                (after_frac, name_at(after_frac)?)
            } else {
                return None;
            }
        }
    };
    Some(Segment {
        start: pos,
        end,
        stride: chars[pos..stride_end].iter().collect(),
        name: chars[name_start..end].iter().collect(),
    })
}

/// `opattern.split(freq)` as (separator, stride, name) triples and the rest.
fn split_freq(freq: &str) -> (Vec<(String, String, String)>, String) {
    let chars: Vec<char> = freq.chars().collect();
    let mut segments = Vec::new();
    let mut last = 0;
    let mut pos = 0;
    while pos < chars.len() {
        match match_at(&chars, pos) {
            Some(seg) => {
                let sep: String = chars[last..seg.start].iter().collect();
                segments.push((sep, seg.stride, seg.name));
                last = seg.end;
                pos = seg.end;
            }
            None => pos += 1,
        }
    }
    (segments, chars[last..].iter().collect())
}

/// `deprec_to_valid_alias.get(name)`.
fn deprecated_alias(name: &str) -> Option<String> {
    const MONTHS: [&str; 12] = [
        "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
    ];
    let simple = match name {
        "H" => Some("h"),
        "BH" => Some("bh"),
        "CBH" => Some("cbh"),
        "T" => Some("min"),
        "S" => Some("s"),
        "L" => Some("ms"),
        "U" => Some("us"),
        "N" => Some("ns"),
        "AS" => Some("YS"),
        "A" => Some("Y"),
        _ => None,
    };
    if let Some(valid) = simple {
        return Some(valid.to_owned());
    }
    let (head, month) = name.split_once('-')?;
    if !MONTHS.contains(&month) {
        return None;
    }
    match head {
        "AS" => Some(format!("YS-{month}")),
        "A" => Some(format!("Y-{month}")),
        _ => None,
    }
}

/// `raise_invalid_freq(freq, extra_message)`.
fn invalid_freq(freq: &str, extra: Option<&str>) -> PdError {
    let mut msg = format!("Invalid frequency: {freq}.");
    if let Some(extra) = extra {
        msg.push(' ');
        msg.push_str(extra);
    }
    if let Some(valid) = deprecated_alias(freq) {
        msg.push_str(&format!(" Did you mean {valid}?"));
    }
    PdError::value(msg)
}

/// `repr(err)` of a `ValueError` or `TypeError`.
fn err_repr(err: &PdError) -> String {
    if err.class == "KeyError" {
        // `str(KeyError(key))` is already `repr(key)`.
        return format!("KeyError({})", err.message);
    }
    format!("{}({})", err.class, pystr::repr(&err.message))
}

/// `c_OFFSET_RENAMED_FREQSTR.get(alias_upper)`.
fn renamed(upper: &str) -> Option<String> {
    let (head, tail) = match upper.split_once('-') {
        Some((h, t)) => (h, Some(t)),
        None => (upper, None),
    };
    let new_head = match head {
        "M" | "BM" | "CBM" | "SM" if tail.is_none() => format!("{head}E"),
        "Q" | "Y" | "BY" | "BQ" => format!("{head}E"),
        _ => return None,
    };
    match tail {
        None => Some(new_head),
        Some(month) => {
            let months = [
                "DEC", "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV",
            ];
            months
                .contains(&month)
                .then(|| format!("{new_head}-{month}"))
        }
    }
}

/// `_warn_about_deprecated_aliases(name, is_period=False)` (without the warning).
fn undeprecate(name: &str) -> String {
    const LITE: [&str; 7] = ["W", "QE", "YE", "YS", "BYE", "BYS", "Min"];
    if LITE.contains(&name) {
        return name.to_owned();
    }
    let replacement = match name {
        "w" => Some("W".to_owned()),
        "d" => Some("D".to_owned()),
        "b" => Some("B".to_owned()),
        "c" => Some("C".to_owned()),
        "MIN" => Some("min".to_owned()),
        "US" => Some("us".to_owned()),
        "NS" => Some("ns".to_owned()),
        _ => name
            .strip_prefix("w-")
            .filter(|day| ["mon", "tue", "wed", "thu", "fri", "sat", "sun"].contains(day))
            .map(|day| format!("W-{}", day.to_uppercase())),
    };
    if let Some(r) = replacement {
        return r;
    }
    let values = |s: &str| {
        matches!(s, "W" | "D" | "B" | "C" | "min" | "us" | "ns")
            || s.strip_prefix("W-")
                .is_some_and(|d| ["MON", "TUE", "WED", "THU", "FRI", "SAT", "SUN"].contains(&d))
    };
    for candidate in [pystr::lower(name), pystr::upper(name)] {
        if candidate != name && values(&candidate) {
            return candidate;
        }
    }
    name.to_owned()
}

/// `_validate_to_offset_alias(alias, is_period=False)`.
fn validate_alias(alias: &str) -> PdResult<()> {
    if deprecated_alias(alias).is_some() {
        return Err(invalid_freq(alias, None));
    }
    let upper = pystr::upper(alias);
    if let Some(new) = renamed(&upper) {
        return Err(PdError::value(format!(
            "'{alias}' is no longer supported for offsets. Please use '{new}' instead."
        )));
    }
    let head = upper.split('-').next().unwrap_or("");
    if upper != alias
        && !["s", "ms", "us", "ns"].contains(&pystr::lower(alias).as_str())
        && (head.ends_with('S') || head.ends_with('E'))
    {
        return Err(invalid_freq(alias, None));
    }
    Ok(())
}

/// The prefixes of `prefix_mapping` (offset classes pandas has and this crate has not,
/// besides the ticks and `D`).
const UNPORTED_PREFIXES: [&str; 30] = [
    "YS", "YE", "BYS", "BYE", "B", "BMS", "BME", "BQE", "BQS", "BHYE", "BHYS", "bh", "C", "CBME",
    "CBMS", "cbh", "ME", "MS", "SME", "SMS", "W", "QE", "QS", "HYE", "HYS", "WOM", "LWOM", "RE",
    "REQ", "D",
];

/// `_get_offset(name)` for a name that is not one of `_tick_klass_factor`.
fn get_offset(name: &str) -> PdResult<Offset> {
    let mut split = name.split('-');
    let head = split.next().unwrap_or("");
    let suffix: Vec<&str> = split.collect();
    let fail = |err: PdError| {
        invalid_freq(
            name,
            Some(&format!(
                "Failed to parse with error message: {}.",
                err_repr(&err)
            )),
        )
    };
    let single = |offset: Offset| -> PdResult<Offset> {
        match suffix.as_slice() {
            [] => Ok(offset),
            [""] => Ok(offset),
            [s] => Err(fail(PdError::value(format!("Bad freq suffix {s}")))),
            more => Err(fail(PdError::type_error(format!(
                "_from_name() takes at most 1 positional argument ({} given)",
                more.len()
            )))),
        }
    };
    if let Some((unit, 1)) = TickUnit::of_name(head) {
        return single(Offset::Tick(unit, 1));
    }
    if head == "D" {
        return single(Offset::Day(1));
    }
    if UNPORTED_PREFIXES.contains(&head) {
        return Err(PdError::not_implemented(format!(
            "the offset class of the frequency {} is not ported",
            pystr::repr(name)
        )));
    }
    Err(fail(PdError::new("KeyError", pystr::repr(head))))
}

/// `to_offset(freq)` for a frequency string.
///
/// # Errors
///
/// `ValueError("Invalid frequency: ...")` as pandas words it, `OverflowError` for a count
/// beyond `int64`, and `NotImplementedError` for the offset classes not ported.
pub fn to_offset(freq: &str) -> PdResult<Offset> {
    let result = parse_freq(freq).map_err(|err| {
        // `except (ValueError, TypeError)`: the subclasses of `ValueError` too.
        if err.is_value_error() || err.class == "TypeError" {
            invalid_freq(
                freq,
                Some(&format!(
                    "Failed to parse with error message: {}",
                    err_repr(&err)
                )),
            )
        } else {
            err
        }
    })?;
    let Some(result) = result else {
        return Err(invalid_freq(freq, None));
    };
    if let Offset::Tick(TickUnit::Hour, n) = result
        && n % 24 == 0
        && (freq.contains('d') || freq.contains('D'))
    {
        return Ok(Offset::Day(eos_time::pyint::floor_div(n, 24)));
    }
    Ok(result)
}

/// The loop of `to_offset` over the segments of a frequency string.
fn parse_freq(freq: &str) -> PdResult<Option<Offset>> {
    let (segments, rest) = split_freq(freq);
    if !rest.is_empty() && !rest.chars().all(pystr::is_space) {
        return Err(PdError::value("last element must be blank"));
    }
    let mut result: Option<Offset> = None;
    let mut stride_sign: Option<i64> = None;
    for (index, (sep, stride, name)) in segments.into_iter().enumerate() {
        let name = undeprecate(&name);
        validate_alias(&name)?;
        let name = if name == "Min" {
            "min".to_owned()
        } else {
            name
        };
        if !sep.is_empty() && !sep.chars().all(pystr::is_space) {
            return Err(PdError::value("separator must be spaces"));
        }
        let sign = *stride_sign.get_or_insert(if stride.starts_with('-') { -1 } else { 1 });
        let tick_info = TickUnit::of_name(&name);
        let parsed = match tick_info {
            None => Some(get_offset(&name)?),
            Some(_) => None,
        };
        let offset = if tick_info.is_some() && stride.contains('.') {
            let unit = if name == "D" { "D" } else { name.as_str() };
            let one = Timedelta::new(&TdInput::Int(1), Some(unit))?
                .ok_or_else(|| PdError::value("NaT"))?;
            let off = delta_to_tick(&one)?;
            let mut offset = off.mul_float(pystr::float(&stride)?)?;
            if index != 0 {
                offset = offset.mul_int(sign)?;
            }
            offset
        } else {
            let int_stride = if stride.is_empty() {
                BigInt::from(1)
            } else {
                pystr::int(&stride)?
            };
            let int_stride = if index != 0 {
                int_stride.mul_i64(sign)
            } else {
                int_stride
            };
            match (tick_info, parsed) {
                (Some((unit, factor)), _) => {
                    Offset::Tick(unit, offset_n(&int_stride.mul_i64(factor))?)
                }
                (None, Some(offset)) => offset.mul_int(
                    int_stride
                        .to_i64()
                        .ok_or_else(|| PdError::overflow(TOO_LARGE))?,
                )?,
                (None, None) => return Ok(None),
            }
        };
        result = Some(match result {
            None => offset,
            Some(previous) => previous.add_tick(&offset)?,
        });
    }
    Ok(result)
}

/// Equality as a Rust key, see [`Offset`]: defined for every offset, also where
/// Python's `==` raises.
impl PartialEq for Offset {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Offset::Tick(..), Offset::Tick(..)) => self.tick_nanos() == other.tick_nanos(),
            (Offset::Day(n), Offset::Day(m)) => n == m,
            (Offset::DateOffset { n, days }, Offset::DateOffset { n: m, days: e }) => {
                n == m && days == e
            }
            _ => false,
        }
    }
}

impl Eq for Offset {}

impl Hash for Offset {
    fn hash<H: Hasher>(&self, state: &mut H) {
        match self {
            Offset::Tick(..) => (0_u8, self.tick_nanos()).hash(state),
            Offset::Day(n) => (1_u8, *n).hash(state),
            Offset::DateOffset { n, days } => (2_u8, *n, *days).hash(state),
        }
    }
}
