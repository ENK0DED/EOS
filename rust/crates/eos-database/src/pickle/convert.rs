//! Date-times of `eos-time` as pickle values and back: what `pickle.dumps` writes for a
//! date-time of a record dump and what `pickle.loads` gives the record class.

use std::rc::Rc;

use eos_time::datetime::{DateTime, DtClass, Naive};
use eos_time::timedelta::{Num, TimeDelta};
use eos_time::tz::{self, Tz, ZoneClass};

use super::{DateTimeForm, DateTimeObj, DeltaObj, Global, PickleError, Value, ZoneObj};

/// The pickle value of a date-time (`DateTime.__reduce_ex__`).
///
/// pendulum's reduction leaves out the fold, as Python does. A zone read from a file
/// without a key cannot be pickled in Python either.
pub fn datetime_value(dt: &DateTime) -> Result<Value, PickleError> {
    let (module, form) = match dt.class {
        DtClass::Stdlib => ("datetime", DateTimeForm::Stdlib),
        DtClass::Pendulum => ("pendulum.datetime", DateTimeForm::Pendulum),
        DtClass::Pydantic => ("pydantic_extra_types.pendulum_dt", DateTimeForm::Pendulum),
    };
    let name = if dt.class == DtClass::Stdlib {
        "datetime"
    } else {
        "DateTime"
    };
    let n = &dt.n;
    let tz = match &dt.tz {
        None => Value::None,
        Some(tz) => zone_value(tz)?,
    };
    Ok(Value::DateTime(Rc::new(DateTimeObj {
        class: Global::new(module, name),
        form,
        fields: [
            n.year,
            i64::from(n.month),
            i64::from(n.day),
            i64::from(n.hour),
            i64::from(n.minute),
            i64::from(n.second),
            i64::from(n.microsecond),
        ],
        fold: if form == DateTimeForm::Stdlib {
            dt.fold
        } else {
            0
        },
        tz,
    })))
}

/// The pickle value of a tzinfo.
pub fn zone_value(tz: &Tz) -> Result<Value, PickleError> {
    Ok(Value::Zone(Rc::new(match tz {
        Tz::Zone(zone) => {
            let Some(key) = &zone.key else {
                return Err(PickleError::Unsupported(
                    "a zone read from a file without a key".to_owned(),
                ));
            };
            let class = match zone.class {
                ZoneClass::Pendulum => Global::new("pendulum.tz.timezone", "Timezone"),
                ZoneClass::Stdlib => Global::new("zoneinfo", "ZoneInfo"),
            };
            ZoneObj::Key {
                class,
                key: Value::interned(key),
                from_cache: Value::int(1),
            }
        }
        Tz::Fixed(fixed) => fixed_zone(fixed),
        // `pydantic_core.TzInfo` is a fixed offset: written as the pendulum
        // `FixedTimezone` of that offset, as a fixed zone is, so it reads back as one
        // (equal offset, equal date-times; Python pickles its own class).
        Tz::Core(core) => match eos_time::tz::fixed(i64::from(core.seconds), None) {
            Tz::Fixed(fixed) => fixed_zone(&fixed),
            _ => {
                return Err(PickleError::Unsupported(
                    "a pydantic-core zone that is no fixed offset".to_owned(),
                ));
            }
        },
        Tz::Std(std) => ZoneObj::Std {
            offset: delta_value(
                std.offset.days(),
                std.offset.seconds(),
                std.offset.microseconds(),
            ),
            name: std.name.as_deref().map(Value::str),
        },
    })))
}

/// The pickle value of a pendulum `FixedTimezone`.
fn fixed_zone(fixed: &eos_time::tz::FixedTz) -> ZoneObj {
    ZoneObj::Fixed {
        offset: Value::int(fixed.offset),
        name: Value::str(&fixed.name),
        utcoffset: delta_value(0, fixed.offset, 0),
    }
}

/// A `datetime.timedelta` of normalized parts.
fn delta_value(days: i64, seconds: i64, microseconds: i64) -> Value {
    // The parts of a tzinfo offset are normalized already.
    Value::Delta(Rc::new(DeltaObj {
        class: Global::new("datetime", "timedelta"),
        days,
        seconds,
        microseconds,
    }))
}

/// The date-time a pickle value stands for, as `pickle.loads` builds it.
pub fn value_datetime(value: &Value) -> Result<DateTime, PickleError> {
    let Value::DateTime(dt) = value else {
        return Err(PickleError::Unsupported(format!(
            "a {} where a date-time is expected",
            value.type_name()
        )));
    };
    let class = match (dt.class.module.as_str(), dt.class.name.as_str()) {
        ("datetime", "datetime") => DtClass::Stdlib,
        ("pendulum.datetime", "DateTime") => DtClass::Pendulum,
        ("pydantic_extra_types.pendulum_dt", "DateTime") => DtClass::Pydantic,
        _ => {
            return Err(PickleError::Unsupported(format!(
                "the date-time class {}.{}",
                dt.class.module, dt.class.name
            )));
        }
    };
    let [y, mo, d, h, mi, s, us] = dt.fields;
    let n = Naive::new(y, mo, d, h, mi, s, us)?;
    let tz = match &dt.tz {
        Value::None => None,
        Value::Zone(zone) => Some(value_zone(zone)?),
        other => {
            return Err(PickleError::Unsupported(format!(
                "a tzinfo of type {}",
                other.type_name()
            )));
        }
    };
    Ok(DateTime {
        n,
        fold: dt.fold,
        tz,
        class,
    })
}

/// The tzinfo a zone value stands for.
fn value_zone(zone: &ZoneObj) -> Result<Tz, PickleError> {
    match zone {
        ZoneObj::Key { class, key, .. } => {
            let Some(key) = key.as_str() else {
                return Err(PickleError::Unsupported(
                    "a zone key that is no str".to_owned(),
                ));
            };
            let zone_class = if class.module == "zoneinfo" {
                ZoneClass::Stdlib
            } else {
                ZoneClass::Pendulum
            };
            Ok(tz::zone(key, zone_class)?)
        }
        ZoneObj::Fixed { offset, name, .. } => {
            let Value::Int(super::PyInt::Small(offset)) = offset else {
                return Err(PickleError::Unsupported(
                    "a FixedTimezone offset that is no small int".to_owned(),
                ));
            };
            Ok(tz::fixed(*offset, name.as_str()))
        }
        ZoneObj::Std { offset, name } => {
            let Value::Delta(delta) = offset else {
                return Err(PickleError::Unsupported(
                    "a timezone offset that is no timedelta".to_owned(),
                ));
            };
            let offset = TimeDelta::new(
                Num::Int(delta.days),
                Num::Int(delta.seconds),
                Num::Int(delta.microseconds),
                Num::Int(0),
                Num::Int(0),
                Num::Int(0),
                Num::Int(0),
            )?;
            let name = name.as_ref().and_then(Value::as_str).map(str::to_owned);
            Ok(tz::std_timezone(offset, name))
        }
    }
}
