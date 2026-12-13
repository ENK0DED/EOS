//! The presence models of `prediction/presence.py` that the thermal planning reads:
//! `PresenceAbsence` (a reported absence, with `resolve`), `PresenceCorrection` (a manual
//! lease) and `PresenceEstimate` (the presence probability of one interval), declared on
//! `eos-pydantic` with the date-time types of `eos-pydantic-time`.
//!
//! `PresenceAbsence` is also declared in `eos-providersettings`, there without the date
//! fields; this declaration is the complete one, and the two are to be joined once both
//! crates are merged (see `rust/PORTING.md`).

use std::cmp::Ordering;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, OnceLock};

use eos_pydantic::schema::{Config, Extra, Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;
use eos_pydantic_time as pt;
use eos_pydantic_time::objects::as_datetime;
use eos_pydantic_time::value::fn_error;
use eos_time::datetime::{DateTime, DtClass, Replace, convert};
use eos_time::tz::{self, Tz, ZoneClass};

use crate::error::{Error, Result};
use crate::fields::{datetime_field, get};
use crate::thermalmodels::model_after;

/// `PydanticBaseModel.model_config` of `core/pydantic.py`.
#[must_use]
pub fn pydantic_base_config() -> Config {
    Config {
        arbitrary_types_allowed: true,
        use_enum_values: true,
        validate_assignment: true,
        ..Config::default()
    }
}

/// `PydanticBaseModel._uuid = PrivateAttr(default_factory=lambda: str(uuid.uuid4()))`: a new
/// text for each instance, so that two instances are never equal and hash apart, as in the
/// reference. The text counts up instead of being random: no result of the reference
/// depends on its value.
pub(crate) fn with_uuid(builder: ModelBuilder) -> ModelBuilder {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    builder.private_attr("_uuid", || {
        let n = NEXT.fetch_add(1, AtomicOrdering::Relaxed);
        Value::from(format!("00000000-0000-4000-8000-{n:012x}").as_str())
    })
}

/// `core/pydantic.py:PydanticBaseModel`.
// WAITING (eos-commonsettings): the crate that ports `config/configabc.py` declares
// `PydanticBaseModel` and `SettingsBaseModel`; these two stand-ins go then.
#[must_use]
pub fn pydantic_base_model() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        with_uuid(ModelBuilder::new("PydanticBaseModel"))
            .config(pydantic_base_config())
            .build()
    })
}

/// `config/configabc.py:SettingsBaseModel`: `PydanticBaseModel` with the class variable
/// `config` (set by `ConfigEOS`; no field).
// WAITING (eos-commonsettings): stand-in, see `pydantic_base_model`.
#[must_use]
pub fn settings_base_model() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        with_uuid(ModelBuilder::new("SettingsBaseModel"))
            .config(pydantic_base_config())
            .subclass_of(pydantic_base_model())
            .build()
    })
}

/// `UTC.convert(value)` with pendulum's `UTC`: an aware value in UTC, a naive one read as a
/// UTC wall time.
pub(crate) fn utc_convert(dt: &DateTime) -> std::result::Result<DateTime, FnError> {
    convert(&tz::utc(), dt, false).map_err(|e| fn_error(&e))
}

fn literal(values: &[&str]) -> Type {
    Type::Literal(values.iter().map(|v| Value::from(*v)).collect())
}

/// `extra="forbid", frozen=True` on the configuration of `PydanticBaseModel`.
fn frozen_forbid() -> Config {
    Config {
        extra: Extra::Forbid,
        frozen: true,
        ..pydantic_base_config()
    }
}

/// `PresenceAbsence`: a reported absence (away from `start` until `end`, `None`: until
/// revoked) of some presence areas (`zone_ids`, empty: all).
#[must_use]
pub fn presence_absence() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        with_uuid(ModelBuilder::new("PresenceAbsence"))
            .config(frozen_forbid())
            .subclass_of(settings_base_model())
            .field(
                "start",
                pt::datetime(),
                Field::required().examples(vec![Value::from("2026-12-24T08:00:00+01:00")]),
            )
            .field(
                "end",
                Type::optional(pt::datetime()),
                Field::default(Value::None)
                    .examples(vec![Value::from("2026-12-28T18:00:00+01:00")]),
            )
            .field(
                "zone_ids",
                Type::list(Type::Str),
                Field::factory("list", || Value::List(Vec::new())).max_length(16),
            )
            .field(
                "label",
                Type::optional(Type::Str),
                Field::default(Value::None)
                    .max_length(80)
                    .examples(vec![Value::from("Holiday")]),
            )
            .model_validator(
                "validate_period",
                model_after(|model| {
                    if matches!(get(model, "end"), Some(Value::None)) {
                        return Ok(());
                    }
                    let start = datetime_field(model, "start")?;
                    let end = datetime_field(model, "end")?;
                    if start.tz.is_none() != end.tz.is_none() {
                        return Err(FnError::Value(
                            "Absence start and end must both carry an offset or both not".into(),
                        ));
                    }
                    let order = utc_convert(end)?
                        .py_cmp(&utc_convert(start)?)
                        .map_err(|e| fn_error(&e))?;
                    if order != Ordering::Greater {
                        return Err(FnError::Value("Absence end must be after its start".into()));
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// `PresenceCorrection`: a manual comfort or away lease of one zone, at most seven days.
#[must_use]
pub fn presence_correction() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        with_uuid(ModelBuilder::new("PresenceCorrection"))
            .config(frozen_forbid())
            .subclass_of(pydantic_base_model())
            .field("zone_id", Type::Str, Field::required().min_length(1))
            .field("kind", literal(&["comfort", "away"]), Field::required())
            .field("issued_at", pt::aware_datetime(), Field::required())
            .field("valid_until", pt::aware_datetime(), Field::required())
            .model_validator(
                "validate_lease",
                model_after(|model| {
                    let until = utc_convert(datetime_field(model, "valid_until")?)?;
                    let issued = utc_convert(datetime_field(model, "issued_at")?)?;
                    let duration = until
                        .sub_dt(&issued)
                        .map_err(|e| fn_error(&e))?
                        .total_seconds();
                    if !(0.0 < duration && duration <= 7.0 * 86_400.0) {
                        return Err(FnError::Value(
                            "Presence correction lease must be positive and at most seven days"
                                .into(),
                        ));
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// `PresenceEstimate`: the presence probability of one interval and where it comes from.
#[must_use]
pub fn presence_estimate() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let probability = || {
            Field::default(Value::None)
                .ge(Value::from(0))
                .le(Value::from(1))
        };
        with_uuid(ModelBuilder::new("PresenceEstimate"))
            .config(Config {
                allow_inf_nan: false,
                ..frozen_forbid()
            })
            .subclass_of(pydantic_base_model())
            .field("date_time", pt::aware_datetime(), Field::required())
            .field("probability", Type::optional(Type::Float), probability())
            .field(
                "historical_probability",
                Type::optional(Type::Float),
                probability(),
            )
            .field(
                "probability_upper",
                Type::optional(Type::Float),
                probability(),
            )
            .field(
                "support_days",
                Type::Int,
                Field::default(Value::from(0)).ge(Value::from(0)),
            )
            .field(
                "history_is_provisional",
                Type::Bool,
                Field::default(Value::Bool(false)),
            )
            .field(
                "require_comfort",
                Type::Bool,
                Field::default(Value::Bool(true)),
            )
            .field(
                "source",
                literal(&[
                    "unknown",
                    "history",
                    "sensor_present",
                    "sensor_absent",
                    "manual_comfort",
                    "manual_away",
                    "reported_absence",
                    "reported_return",
                ]),
                Field::required(),
            )
            .build()
    })
}

/// `Timezone(name)` of pendulum.
///
/// # Errors
///
/// `InvalidTimezone` for a name without zone data, the `ValueError` of `zoneinfo` for a key
/// that is no normalized relative path.
pub(crate) fn pendulum_timezone(name: &str) -> Result<Tz> {
    Ok(tz::zone(name, ZoneClass::Pendulum)?)
}

/// `value.replace(tzinfo=zone)` of a naive value: the standard library attaches the zone
/// and keeps the wall time and its fold; pendulum's `replace` goes through `create`, which
/// moves a wall time in a gap forward and keeps the fold.
pub(crate) fn attach_zone(value: &DateTime, zone: &Tz) -> Result<DateTime> {
    match value.class {
        DtClass::Stdlib => Ok(DateTime {
            tz: Some(zone.clone()),
            ..value.clone()
        }),
        DtClass::Pendulum | DtClass::Pydantic => Ok(value.p_replace(&Replace {
            tzinfo: Some(Some(zone.clone())),
            ..Replace::default()
        })?),
    }
}

/// The `AttributeError` of reading `.tzinfo` of a value that is no date-time (a field that
/// `model_construct` or an assignment set).
pub(crate) fn no_tzinfo(value: &Value) -> Error {
    Error::Other {
        class: "AttributeError",
        message: format!("'{}' object has no attribute 'tzinfo'", value.type_name()),
    }
}

/// The date-time a field holds, or the `AttributeError` of `.tzinfo`.
pub(crate) fn datetime_or_no_tzinfo(value: &Value) -> Result<&DateTime> {
    as_datetime(value).ok_or_else(|| no_tzinfo(value))
}

/// `PresenceAbsence.resolve(timezone_name)`: the epoch seconds of `start` and `end`, a naive
/// bound read in the zone `timezone_name` (attached with its fold).
///
/// # Errors
///
/// The errors of `Timezone(timezone_name)`; `ValueError("Absence end must be after its start
/// in the configured time zone")`; the `AttributeError` of a bound that is no date-time (from
/// `model_construct`); the `OverflowError` of `timestamp`.
pub fn resolve(absence: &Value, timezone_name: &str) -> Result<(f64, Option<f64>)> {
    let zone = pendulum_timezone(timezone_name)?;
    let stamp = |value: &Value| -> Result<f64> {
        let value = datetime_or_no_tzinfo(value)?;
        let aware = if value.tz.is_some() {
            value.clone()
        } else {
            attach_zone(value, &zone)?
        };
        Ok(aware.timestamp()?)
    };
    let field = |name: &str| {
        get(absence, name).ok_or_else(|| Error::Other {
            class: "AttributeError",
            message: format!("'PresenceAbsence' object has no attribute '{name}'"),
        })
    };
    let start = stamp(field("start")?)?;
    let end = match field("end")? {
        Value::None => None,
        end => Some(stamp(end)?),
    };
    if let Some(end) = end
        && end <= start
    {
        return Err(Error::value(
            "Absence end must be after its start in the configured time zone",
        ));
    }
    Ok((start, end))
}
