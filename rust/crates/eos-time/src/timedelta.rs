//! Python's `datetime.timedelta` (CPython's C implementation, `Modules/_datetimemodule.c`).

use crate::error::{PyError, PyResult};
use crate::pyint::{BigInt, floor_div_128, modulo_128};
use crate::pystr::float_repr;

/// Microseconds per second, minute, hour, day and week.
const US_PER_SECOND: i128 = 1_000_000;

/// A number argument of a Python constructor: an `int` or a `float`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Num {
    /// A Python `int`.
    Int(i64),
    /// A Python `float`.
    Float(f64),
}

impl Num {
    /// `0`.
    pub const ZERO: Num = Num::Int(0);

    /// Python's truth value.
    pub fn is_nonzero(self) -> bool {
        match self {
            Num::Int(i) => i != 0,
            Num::Float(f) => f != 0.0,
        }
    }

    /// The value as a float (`float(x)`).
    pub fn as_f64(self) -> f64 {
        match self {
            Num::Int(i) => i as f64,
            Num::Float(f) => f,
        }
    }
}

/// `datetime.timedelta`: normalized days, seconds and microseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TimeDelta {
    days: i64,
    seconds: i64,
    microseconds: i64,
}

/// C `modf`: fractional and integral part, both with the sign of `x`.
fn modf(x: f64) -> (f64, f64) {
    if x.is_infinite() {
        return (0.0_f64.copysign(x), x);
    }
    let int = x.trunc();
    ((x - int).copysign(x), int)
}

/// A constructor argument: a [`Num`] or an `int` beyond 64 bits.
#[derive(Clone, Debug)]
pub enum WideNum {
    /// An `int` of 64 bits or a `float`.
    Num(Num),
    /// An `int` of any size.
    Int(BigInt),
}

impl WideNum {
    /// An `int`: [`WideNum::Num`] when it fits 64 bits.
    pub fn int(value: BigInt) -> WideNum {
        match value.to_i64() {
            Some(i) => WideNum::Num(Num::Int(i)),
            None => WideNum::Int(value),
        }
    }

    /// The value as a [`Num`], `None` for an `int` beyond 64 bits.
    pub fn narrow(&self) -> Option<Num> {
        match self {
            WideNum::Num(n) => Some(*n),
            WideNum::Int(_) => None,
        }
    }
}

/// `accum()` of `delta_new`: adds `num * factor` microseconds to `sofar` (Python
/// `int` arithmetic, exact at any size).
fn accum(sofar: &BigInt, num: Num, factor: i64, leftover: &mut f64) -> PyResult<BigInt> {
    match num {
        Num::Int(i) => Ok(sofar.add(&BigInt::from(i).mul_i64(factor))),
        Num::Float(dnum) => {
            let (fracpart, intpart) = modf(dnum);
            let x = BigInt::from_f64(intpart)?;
            let sum = sofar.add(&x.mul_i64(factor));
            if fracpart == 0.0 {
                return Ok(sum);
            }
            #[allow(clippy::cast_precision_loss)]
            let scaled = factor as f64 * fracpart;
            let (fracpart, intpart) = modf(scaled);
            let x = BigInt::from_f64(intpart)?;
            *leftover += fracpart;
            Ok(sum.add(&x))
        }
    }
}

/// C `round()`: halves away from zero.
fn c_round(x: f64) -> f64 {
    let t = x.trunc();
    if (x - t).abs() >= 0.5 {
        t + x.signum()
    } else {
        t
    }
}

impl TimeDelta {
    /// `timedelta(0)`.
    pub const ZERO: TimeDelta = TimeDelta {
        days: 0,
        seconds: 0,
        microseconds: 0,
    };

    /// `timedelta(days, seconds, microseconds, milliseconds, minutes, hours, weeks)` with
    /// Python numbers (`delta_new`).
    ///
    /// # Errors
    ///
    /// `OverflowError` or `ValueError` as CPython raises them for values out of range,
    /// NaN and infinities.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        days: Num,
        seconds: Num,
        microseconds: Num,
        milliseconds: Num,
        minutes: Num,
        hours: Num,
        weeks: Num,
    ) -> PyResult<Self> {
        Self::build(
            WideNum::Num(days),
            seconds,
            microseconds,
            milliseconds,
            minutes,
            hours,
            weeks,
        )
    }

    /// [`TimeDelta::new`] with an `int` of days beyond 64 bits (`days + years * 365 + months *
    /// 30` of `pendulum.Duration`).
    ///
    /// # Errors
    ///
    /// As [`TimeDelta::new`].
    pub fn with_wide_days(
        days: i128,
        seconds: Num,
        microseconds: Num,
        milliseconds: Num,
        minutes: Num,
        hours: Num,
        weeks: Num,
    ) -> PyResult<Self> {
        Self::build(
            WideNum::Int(BigInt::from_i128(days)),
            seconds,
            microseconds,
            milliseconds,
            minutes,
            hours,
            weeks,
        )
    }

    /// [`TimeDelta::with_wide_days`] for days of any size.
    ///
    /// # Errors
    ///
    /// As [`TimeDelta::new`].
    pub fn with_big_days(
        days: &BigInt,
        seconds: Num,
        microseconds: Num,
        milliseconds: Num,
        minutes: Num,
        hours: Num,
        weeks: Num,
    ) -> PyResult<Self> {
        Self::build(
            WideNum::Int(days.clone()),
            seconds,
            microseconds,
            milliseconds,
            minutes,
            hours,
            weeks,
        )
    }

    fn build(
        days: WideNum,
        seconds: Num,
        microseconds: Num,
        milliseconds: Num,
        minutes: Num,
        hours: Num,
        weeks: Num,
    ) -> PyResult<Self> {
        Self::from_wide(
            days,
            WideNum::Num(seconds),
            WideNum::Num(microseconds),
            WideNum::Num(milliseconds),
            WideNum::Num(minutes),
            WideNum::Num(hours),
            WideNum::Num(weeks),
        )
    }

    /// [`TimeDelta::new`] with `int` arguments of any size.
    ///
    /// # Errors
    ///
    /// As [`TimeDelta::new`].
    pub fn from_wide(
        days: WideNum,
        seconds: WideNum,
        microseconds: WideNum,
        milliseconds: WideNum,
        minutes: WideNum,
        hours: WideNum,
        weeks: WideNum,
    ) -> PyResult<Self> {
        let mut x = BigInt::zero();
        let mut leftover = 0.0_f64;
        let parts = [
            (microseconds, 1),
            (milliseconds, 1_000),
            (seconds, 1_000_000),
            (minutes, 60_000_000),
            (hours, 3_600_000_000),
            (days, 86_400_000_000),
            (weeks, 604_800_000_000),
        ];
        for (num, factor) in parts {
            match num {
                WideNum::Num(num) if num.is_nonzero() => {
                    x = accum(&x, num, factor, &mut leftover)?;
                }
                WideNum::Int(i) => {
                    x = x.add(&i.mul_i64(factor));
                }
                _ => {}
            }
        }
        if leftover != 0.0 {
            let mut whole_us = c_round(leftover);
            if (whole_us - leftover).abs() == 0.5 {
                let x_is_odd = if x.divmod_i64(2).1 != 0 { 1.0 } else { 0.0 };
                whole_us = 2.0 * c_round((leftover + x_is_odd) * 0.5) - x_is_odd;
            }
            #[allow(clippy::cast_possible_truncation)]
            let whole = whole_us as i64;
            x = x.add(&BigInt::from(whole));
        }
        Self::from_big_microseconds(&x)
    }

    /// `timedelta(seconds=s)` for a float or int.
    ///
    /// # Errors
    ///
    /// As [`TimeDelta::new`].
    pub fn from_seconds(seconds: Num) -> PyResult<Self> {
        Self::new(
            Num::ZERO,
            seconds,
            Num::ZERO,
            Num::ZERO,
            Num::ZERO,
            Num::ZERO,
            Num::ZERO,
        )
    }

    /// `microseconds_to_delta_ex` for a Python `int` of any size.
    ///
    /// # Errors
    ///
    /// `OverflowError` if the days do not fit a C `int` or exceed 999999999.
    pub fn from_big_microseconds(us: &BigInt) -> PyResult<Self> {
        match us.to_i128() {
            Some(v) => Self::from_microseconds(v),
            None => Err(PyError::overflow(
                "Python int too large to convert to C int",
            )),
        }
    }

    /// The delta of a number of microseconds (`microseconds_to_delta_ex`).
    ///
    /// # Errors
    ///
    /// `OverflowError` if the days do not fit.
    pub fn from_microseconds(us: i128) -> PyResult<Self> {
        let seconds = floor_div_128(us, US_PER_SECOND);
        let microseconds = modulo_128(us, US_PER_SECOND);
        let days = floor_div_128(seconds, 86_400);
        let seconds = modulo_128(seconds, 86_400);
        if days > i128::from(i32::MAX) || days < i128::from(i32::MIN) {
            return Err(PyError::overflow(
                "Python int too large to convert to C int",
            ));
        }
        if days.abs() > 999_999_999 {
            return Err(PyError::overflow(format!(
                "days={days}; must have magnitude <= 999999999"
            )));
        }
        Ok(Self {
            days: days as i64,
            seconds: seconds as i64,
            microseconds: microseconds as i64,
        })
    }

    /// A delta of whole seconds.
    ///
    /// # Errors
    ///
    /// `OverflowError` if the days do not fit.
    pub fn from_whole_seconds(seconds: i64) -> PyResult<Self> {
        Self::from_microseconds(i128::from(seconds) * US_PER_SECOND)
    }

    /// `.days`.
    pub fn days(&self) -> i64 {
        self.days
    }

    /// `.seconds` (0 to 86399).
    pub fn seconds(&self) -> i64 {
        self.seconds
    }

    /// `.microseconds` (0 to 999999).
    pub fn microseconds(&self) -> i64 {
        self.microseconds
    }

    /// The whole delta in microseconds.
    pub fn total_microseconds(&self) -> i128 {
        (i128::from(self.days) * 86_400 + i128::from(self.seconds)) * US_PER_SECOND
            + i128::from(self.microseconds)
    }

    /// `.total_seconds()`: the microseconds divided by 10**6, correctly rounded.
    pub fn total_seconds(&self) -> f64 {
        let us = self.total_microseconds();
        let negative = us < 0;
        let magnitude = us.unsigned_abs();
        let text = format!(
            "{}{}.{:06}",
            if negative { "-" } else { "" },
            magnitude / 1_000_000,
            magnitude % 1_000_000
        );
        text.parse().unwrap_or(f64::NAN)
    }

    /// `self + other`.
    ///
    /// # Errors
    ///
    /// `OverflowError` out of range.
    pub fn add(&self, other: &TimeDelta) -> PyResult<TimeDelta> {
        Self::from_microseconds(self.total_microseconds() + other.total_microseconds())
    }

    /// `self - other`.
    ///
    /// # Errors
    ///
    /// `OverflowError` out of range.
    pub fn sub(&self, other: &TimeDelta) -> PyResult<TimeDelta> {
        Self::from_microseconds(self.total_microseconds() - other.total_microseconds())
    }

    /// `-self`.
    ///
    /// # Errors
    ///
    /// `OverflowError` out of range.
    pub fn neg(&self) -> PyResult<TimeDelta> {
        Self::from_microseconds(-self.total_microseconds())
    }

    /// `bool(self)`.
    pub fn is_nonzero(&self) -> bool {
        self.days != 0 || self.seconds != 0 || self.microseconds != 0
    }

    /// `repr(self)`, e.g. `datetime.timedelta(days=1, seconds=3600)`.
    pub fn repr(&self) -> String {
        let mut parts = Vec::new();
        if self.days != 0 {
            parts.push(format!("days={}", self.days));
        }
        if self.seconds != 0 {
            parts.push(format!("seconds={}", self.seconds));
        }
        if self.microseconds != 0 {
            parts.push(format!("microseconds={}", self.microseconds));
        }
        if parts.is_empty() {
            parts.push("0".to_string());
        }
        format!("datetime.timedelta({})", parts.join(", "))
    }

    /// `str(self)`, e.g. `-1 day, 23:00:00` or `0:00:00.500000`.
    pub fn str(&self) -> String {
        let mut text = String::new();
        if self.days != 0 {
            let plural = if self.days.abs() != 1 { "s" } else { "" };
            text.push_str(&format!("{} day{}, ", self.days, plural));
        }
        let (h, rest) = (self.seconds / 3600, self.seconds % 3600);
        text.push_str(&format!("{}:{:02}:{:02}", h, rest / 60, rest % 60));
        if self.microseconds != 0 {
            text.push_str(&format!(".{:06}", self.microseconds));
        }
        text
    }
}

/// Python's repr of a number argument, for messages.
pub fn num_repr(num: Num) -> String {
    match num {
        Num::Int(i) => i.to_string(),
        Num::Float(f) => float_repr(f),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_round_like_cpython() {
        let days = |d| {
            let zero = Num::Int(0);
            TimeDelta::new(Num::Int(d), zero, zero, zero, zero, zero, zero)
                .map(|td| td.days())
                .map_err(|e| e.message)
        };
        assert_eq!(days(999_999_999), Ok(999_999_999));
        assert_eq!(days(-999_999_999), Ok(-999_999_999));
        assert_eq!(
            days(1_000_000_000),
            Err("days=1000000000; must have magnitude <= 999999999".to_owned())
        );
        assert_eq!(
            days(-1_000_000_000),
            Err("days=-1000000000; must have magnitude <= 999999999".to_owned())
        );
        let td = TimeDelta::from_seconds(Num::Float(0.5)).unwrap_or(TimeDelta::ZERO);
        assert_eq!(td.microseconds(), 500_000);
        let td = TimeDelta::from_seconds(Num::Float(-1.0e-6)).unwrap_or(TimeDelta::ZERO);
        assert_eq!(
            (td.days(), td.seconds(), td.microseconds()),
            (-1, 86_399, 999_999)
        );
        let td = TimeDelta::new(
            Num::Float(1.5),
            Num::ZERO,
            Num::Float(0.5),
            Num::ZERO,
            Num::ZERO,
            Num::ZERO,
            Num::ZERO,
        )
        .unwrap_or(TimeDelta::ZERO);
        assert_eq!((td.days(), td.seconds(), td.microseconds()), (1, 43_200, 0));
        assert_eq!(
            TimeDelta::from_seconds(Num::Int(3600)).map(|t| t.total_seconds()),
            Ok(3600.0)
        );
        assert_eq!(
            TimeDelta::from_seconds(Num::Int(-1)).map(|t| t.str()),
            Ok("-1 day, 23:59:59".to_string())
        );
    }
}
