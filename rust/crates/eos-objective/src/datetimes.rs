//! The date-time operations of `reserve.py` and `fullcharge.py`, by the class of the value.
//!
//! A pendulum (or pydantic) `DateTime` has `add` and adds a `timedelta` with pendulum's
//! `_add_timedelta_`; a `datetime.datetime` has neither `add` nor pendulum's addition, see
//! "eos-timewindow" in `rust/PORTING.md`.

use eos_time::datetime::{DateTime, DtClass, Units};
use eos_time::duration::Duration;
use eos_time::error::{Kind, PyError};
use eos_time::timedelta::{Num, TimeDelta};

/// The `AttributeError` of a method that `datetime.datetime` does not have.
fn no_attribute(name: &str) -> PyError {
    PyError::new(
        Kind::AttributeError,
        format!("'datetime.datetime' object has no attribute '{name}'"),
    )
}

/// `dt.add(**units)`.
pub(crate) fn add(dt: &DateTime, units: &Units) -> Result<DateTime, PyError> {
    if dt.class == DtClass::Stdlib {
        return Err(no_attribute("add"));
    }
    dt.add(units)
}

/// `dt.add(seconds=seconds)`.
pub(crate) fn add_seconds(dt: &DateTime, seconds: Num) -> Result<DateTime, PyError> {
    add(
        dt,
        &Units {
            seconds,
            ..Units::default()
        },
    )
}

/// `dt + delta` of a `timedelta`: the standard library's addition for a
/// `datetime.datetime`, pendulum's `_add_timedelta_` (`add(seconds=delta.total_seconds())`)
/// for its classes.
pub(crate) fn plus_timedelta(dt: &DateTime, delta: TimeDelta) -> Result<DateTime, PyError> {
    if dt.class == DtClass::Stdlib {
        return dt.add_td(&delta);
    }
    dt.plus_duration(&Duration::timedelta(delta))
}

/// `dt.add(seconds=slot * slot_seconds)`: Python looks `add` up before it evaluates the
/// argument, so a `datetime.datetime` raises its `AttributeError` before the product.
pub(crate) fn add_slot(dt: &DateTime, slot: i64, slot_seconds: Num) -> Result<DateTime, PyError> {
    if dt.class == DtClass::Stdlib {
        return Err(no_attribute("add"));
    }
    add_seconds(dt, slot_offset(slot, slot_seconds)?)
}

/// `slot * slot_seconds` of an int slot and an int or float slot duration: an int product
/// beyond 64 bits is an int of Python that `add(seconds=...)` refuses with the
/// `OverflowError` of `timedelta` ("Python int too large to convert to C int").
fn slot_offset(slot: i64, slot_seconds: Num) -> Result<Num, PyError> {
    match slot_seconds {
        Num::Int(seconds) => slot
            .checked_mul(seconds)
            .map(Num::Int)
            .ok_or_else(|| PyError::overflow("Python int too large to convert to C int")),
        // `int * float` converts the int with `float()` (to the nearest, ties to even).
        #[allow(clippy::cast_precision_loss)]
        Num::Float(seconds) => Ok(Num::Float(slot as f64 * seconds)),
    }
}
