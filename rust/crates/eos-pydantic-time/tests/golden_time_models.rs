//! Replays the golden cases of `parity/targets/pydantictimemodels.py`: five models of EOS
//! with date-time fields and validators that read them, declared here from the types of
//! this crate.

mod common;

use std::cmp::Ordering;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, OnceLock};

use common::Registry;
use eos_parity::Error;
use eos_pydantic::schema::{Config, Extra, Field, Meta, ModelBuilder, ModelValidatorFn, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;
use eos_pydantic_time as pt;
use eos_pydantic_time::objects::as_datetime;
use eos_pydantic_time::value::fn_error;
use eos_time::datetime::{DateTime, convert};
use eos_time::datetimeutil::{Formatted, Input, to_datetime};
use eos_time::tz;

/// The field `name` of the instance an after validator receives.
fn field<'a>(model: &'a Value, name: &str) -> Result<&'a Value, FnError> {
    match model {
        Value::Model(instance) => instance
            .get(name)
            .ok_or_else(|| FnError::Value(format!("no field {name}"))),
        _ => Err(FnError::Value("not a model".into())),
    }
}

/// The date-time held by the field `name`.
fn datetime_field<'a>(model: &'a Value, name: &str) -> Result<&'a DateTime, FnError> {
    as_datetime(field(model, name)?).ok_or_else(|| FnError::Value(format!("{name} not a datetime")))
}

/// `UTC.convert(value)` with pendulum's `UTC`.
fn utc_convert(dt: &DateTime) -> Result<DateTime, FnError> {
    convert(&tz::utc(), dt, false).map_err(|e| fn_error(&e))
}

fn literal(values: &[&str]) -> Type {
    Type::Literal(values.iter().map(|v| Value::from(*v)).collect())
}

/// `akkudoktoreos/thermal/thermalmodels.py:FiniteNumber`.
fn finite_number() -> Type {
    Type::annotated(
        Type::Float,
        vec![
            Meta::Strict(true),
            Meta::General {
                pattern: None,
                strip_whitespace: None,
                allow_inf_nan: Some(false),
            },
        ],
    )
}

/// `akkudoktoreos/thermal/thermalmodels.py:ThermalModel.model_config`.
fn thermal_config() -> Config {
    Config {
        extra: Extra::Forbid,
        allow_inf_nan: false,
        frozen: true,
        ..Config::default()
    }
}

/// `akkudoktoreos/core/pydantic.py:PydanticBaseModel.model_config`.
fn pydantic_base_config() -> Config {
    Config {
        arbitrary_types_allowed: true,
        use_enum_values: true,
        validate_assignment: true,
        ..Config::default()
    }
}

/// `PydanticBaseModel._uuid = PrivateAttr(default_factory=lambda: str(uuid.uuid4()))`: a new
/// text for each instance, so that two instances are never equal, as in the reference.
fn with_uuid(builder: ModelBuilder) -> ModelBuilder {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    builder.private_attr("_uuid", || {
        let n = NEXT.fetch_add(1, AtomicOrdering::Relaxed);
        Value::from(format!("00000000-0000-4000-8000-{n:012x}").as_str())
    })
}

/// `thermal/thermalmodels.py:ThermalObservation`.
fn thermal_observation() -> ModelBuilder {
    ModelBuilder::new("ThermalObservation")
        .config(thermal_config())
        .field("observed_at", pt::utc_datetime(), Field::required())
        .field(
            "room_temperature_c",
            Type::optional(finite_number()),
            Field::default(Value::None),
        )
        .field(
            "outdoor_temperature_c",
            Type::optional(finite_number()),
            Field::default(Value::None),
        )
        .field(
            "electric_power_w",
            Type::optional(finite_number()),
            Field::default(Value::None).ge(0),
        )
        .model_validator(
            "require_observed_channel",
            ModelValidatorFn::After(Arc::new(|model, _| {
                let mut empty = true;
                for name in [
                    "room_temperature_c",
                    "outdoor_temperature_c",
                    "electric_power_w",
                ] {
                    empty &= matches!(field(model, name)?, Value::None);
                }
                if empty {
                    return Err(FnError::Value(
                        "A thermal observation requires at least one measured channel".into(),
                    ));
                }
                Ok(model.clone())
            })),
        )
}

/// `thermal/thermalmodels.py:ThermalState`.
fn thermal_state() -> ModelBuilder {
    ModelBuilder::new("ThermalState")
        .config(thermal_config())
        .field("estimated_at", pt::utc_datetime(), Field::required())
        .field(
            "based_on_observed_at",
            pt::utc_datetime(),
            Field::required(),
        )
        .field("room_temperature_c", finite_number(), Field::required())
        .field("mass_temperature_c", finite_number(), Field::required())
        .model_validator(
            "check_observation_boundary",
            ModelValidatorFn::After(Arc::new(|model, _| {
                let observed = datetime_field(model, "based_on_observed_at")?;
                let estimated = datetime_field(model, "estimated_at")?;
                if observed.py_cmp(estimated).map_err(|e| fn_error(&e))? == Ordering::Greater {
                    return Err(FnError::Value(
                        "Observation time must not follow state estimation time".into(),
                    ));
                }
                Ok(model.clone())
            })),
        )
}

/// `prediction/presence.py:PresenceCorrection`.
fn presence_correction() -> ModelBuilder {
    with_uuid(ModelBuilder::new("PresenceCorrection"))
        .config(Config {
            extra: Extra::Forbid,
            frozen: true,
            ..pydantic_base_config()
        })
        .field("zone_id", Type::Str, Field::required().min_length(1))
        .field("kind", literal(&["comfort", "away"]), Field::required())
        .field("issued_at", pt::aware_datetime(), Field::required())
        .field("valid_until", pt::aware_datetime(), Field::required())
        .model_validator(
            "validate_lease",
            ModelValidatorFn::After(Arc::new(|model, _| {
                let until = utc_convert(datetime_field(model, "valid_until")?)?;
                let issued = utc_convert(datetime_field(model, "issued_at")?)?;
                let duration = until
                    .sub_dt(&issued)
                    .map_err(|e| fn_error(&e))?
                    .total_seconds();
                if !(0.0 < duration && duration <= 7.0 * 86_400.0) {
                    return Err(FnError::Value(
                        "Presence correction lease must be positive and at most seven days".into(),
                    ));
                }
                Ok(model.clone())
            })),
        )
}

/// `thermal/thermalabsences.py:_instant`: `to_datetime(UTC.convert(value), in_timezone="UTC")`.
fn instant(dt: &DateTime) -> Result<DateTime, FnError> {
    let converted = utc_convert(dt)?;
    match to_datetime(
        &Input::DateTime(converted),
        &Input::None,
        &Input::Str("UTC".into()),
        false,
        false,
    )
    .map_err(|e| fn_error(&e))?
    {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(_) => Err(FnError::Value("to_datetime returned text".into())),
    }
}

/// `thermal/thermalabsences.py:AbsenceRecord`.
fn absence_record() -> ModelBuilder {
    ModelBuilder::new("AbsenceRecord")
        .config(Config {
            extra: Extra::Forbid,
            ..Config::default()
        })
        .field("id", Type::Str, Field::required())
        .field("start", pt::datetime(), Field::required())
        .field(
            "end",
            Type::optional(pt::datetime()),
            Field::default(Value::None),
        )
        .field(
            "zone_ids",
            Type::list(Type::Str),
            Field::factory("list", || Value::List(Vec::new())).max_length(16),
        )
        .field(
            "label",
            Type::optional(Type::Str),
            Field::default(Value::None).max_length(80),
        )
        .model_validator(
            "validate_period",
            ModelValidatorFn::After(Arc::new(|model, _| {
                let start = datetime_field(model, "start")?;
                let end = match field(model, "end")? {
                    Value::None => None,
                    _ => Some(datetime_field(model, "end")?),
                };
                if start.tz.is_none() || end.is_some_and(|end| end.tz.is_none()) {
                    return Err(FnError::Value(
                        "Stored absence bounds must be timezone aware".into(),
                    ));
                }
                if let Some(end) = end {
                    let order = instant(end)?
                        .py_cmp(&instant(start)?)
                        .map_err(|e| fn_error(&e))?;
                    if order != Ordering::Greater {
                        return Err(FnError::Value("Absence end must be after its start".into()));
                    }
                }
                Ok(model.clone())
            })),
        )
}

/// `core/cache.py:CacheFileRecord`.
fn cache_file_record() -> ModelBuilder {
    with_uuid(ModelBuilder::new("CacheFileRecord"))
        .config(pydantic_base_config())
        .field("cache_file", Type::Any, Field::required())
        .field("until_datetime", pt::pendulum_datetime(), Field::required())
        .field(
            "ttl_duration",
            Type::optional(pt::pendulum_duration()),
            Field::default(Value::None),
        )
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        let classes = [
            thermal_observation().build(),
            thermal_state().build(),
            presence_correction().build(),
            absence_record().build(),
            cache_file_record().build(),
        ];
        registry.add(&classes.iter().collect::<Vec<&Arc<_>>>());
        registry
    })
}

#[test]
fn thermal_observation_validate() -> Result<(), Error> {
    common::replay_validate(
        "pydantic/time_models/thermal_observation/validate",
        registry(),
    )
}

#[test]
fn thermal_state_validate() -> Result<(), Error> {
    common::replay_validate("pydantic/time_models/thermal_state/validate", registry())
}

#[test]
fn presence_correction_validate() -> Result<(), Error> {
    common::replay_validate(
        "pydantic/time_models/presence_correction/validate",
        registry(),
    )
}

#[test]
fn absence_record_validate() -> Result<(), Error> {
    common::replay_validate("pydantic/time_models/absence_record/validate", registry())
}

#[test]
fn cache_file_record_validate() -> Result<(), Error> {
    common::replay_validate(
        "pydantic/time_models/cache_file_record/validate",
        registry(),
    )
}

#[test]
fn round_trip() -> Result<(), Error> {
    common::replay_round_trip("pydantic/time_models/round_trip", registry())
}
