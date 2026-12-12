//! `NaT` as the receiver of a method or property (`pandas/_libs/tslibs/nattype.pyx`).
//!
//! The port gives `NaT` as `None` where a timestamp or timedelta is expected
//! (`Option<Timestamp>`), so the methods of [`crate::Timestamp`] and
//! [`crate::Timedelta`] never see it. `NaTType` answers each of their names in one of
//! five ways, which [`attribute`] gives by name: `NaT` itself (the "nat functions", which
//! take and ignore any arguments), `nan`, a constant (also `min` and `max`, the
//! `datetime` constants `NaTType` inherits), `ValueError("NaTType does not support
//! <name>")`, or `AttributeError` for a name `NaTType` lacks (`normalize`, `components`,
//! `to_pytimedelta`, `unit`).

use eos_time::datetime::Naive;

use crate::error::{PdError, PdResult};
use crate::unit::NAT;

/// What `NaT.<name>` (called, for a method) returns.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum NatValue {
    /// `NaT`.
    NaT,
    /// `nan` (a float).
    Nan,
    /// A string: `"NaT"`.
    Str(&'static str),
    /// An int: `value` is `NPY_NAT`, `fold` is 0.
    Int(i64),
    /// A bool: the `is_*` properties are `False`.
    Bool(bool),
    /// `None`: `tz` and `tzinfo`.
    None,
    /// A naive `datetime.datetime`: `min` and `max`, which `NaTType` inherits from
    /// `datetime` (`datetime.min`, `datetime.max`).
    DateTime(Naive),
}

/// The methods that return `NaT` whatever their arguments (`_make_nat_func` and the
/// methods `NaTType` defines to return `c_NaT`).
const NAT_FUNCTIONS: [&str; 11] = [
    "date",
    "to_pydatetime",
    "now",
    "today",
    "round",
    "floor",
    "ceil",
    "tz_convert",
    "tz_localize",
    "replace",
    "as_unit",
];

/// The methods (`_make_nan_func`) and properties that are `nan`.
const NAN_NAMES: [&str; 28] = [
    "weekday",
    "isoweekday",
    "total_seconds",
    "month_name",
    "day_name",
    "year",
    "quarter",
    "month",
    "day",
    "hour",
    "minute",
    "second",
    "millisecond",
    "microsecond",
    "nanosecond",
    "week",
    "day_of_year",
    "dayofyear",
    "weekofyear",
    "days_in_month",
    "daysinmonth",
    "day_of_week",
    "dayofweek",
    "days",
    "seconds",
    "microseconds",
    "nanoseconds",
    "qyear",
];

/// The properties that are `False`.
const FALSE_NAMES: [&str; 7] = [
    "is_leap_year",
    "is_month_start",
    "is_quarter_start",
    "is_year_start",
    "is_month_end",
    "is_quarter_end",
    "is_year_end",
];

/// The methods that raise `ValueError("NaTType does not support <name>")`
/// (`_make_error_func`).
const ERROR_FUNCTIONS: [&str; 21] = [
    "fromisocalendar",
    "isocalendar",
    "dst",
    "utctimetuple",
    "utcoffset",
    "tzname",
    "time",
    "timetuple",
    "timetz",
    "toordinal",
    "ctime",
    "strftime",
    "strptime",
    "utcfromtimestamp",
    "fromtimestamp",
    "fromisoformat",
    "combine",
    "utcnow",
    "timestamp",
    "astimezone",
    "fromordinal",
];

/// `NaT.<name>`, called with any arguments where it is a method.
///
/// # Errors
///
/// `ValueError("NaTType does not support <name>")` for the methods of `datetime` that
/// `NaT` refuses, and `AttributeError("'NaTType' object has no attribute '<name>'")` for
/// any name it lacks. Names whose value is a numpy object (`asm8`, `to_numpy`,
/// `to_datetime64`) or a `datetime.timedelta` (`resolution`) give `NotImplementedError`.
pub fn attribute(name: &str) -> PdResult<NatValue> {
    if NAT_FUNCTIONS.contains(&name) {
        return Ok(NatValue::NaT);
    }
    if NAN_NAMES.contains(&name) {
        return Ok(NatValue::Nan);
    }
    if FALSE_NAMES.contains(&name) {
        return Ok(NatValue::Bool(false));
    }
    if ERROR_FUNCTIONS.contains(&name) {
        return Err(PdError::value(format!("NaTType does not support {name}")));
    }
    match name {
        "isoformat" | "__repr__" | "__str__" => Ok(NatValue::Str("NaT")),
        "value" => Ok(NatValue::Int(NAT)),
        "fold" => Ok(NatValue::Int(0)),
        "tz" | "tzinfo" => Ok(NatValue::None),
        "min" => Ok(NatValue::DateTime(Naive::new(1, 1, 1, 0, 0, 0, 0)?)),
        "max" => Ok(NatValue::DateTime(Naive::new(
            9999, 12, 31, 23, 59, 59, 999_999,
        )?)),
        "asm8" | "to_numpy" | "to_datetime64" | "resolution" => Err(PdError::not_implemented(
            format!("NaT.{name} is a numpy or datetime object, which is not ported"),
        )),
        _ => Err(PdError::new(
            "AttributeError",
            format!("'NaTType' object has no attribute '{name}'"),
        )),
    }
}
