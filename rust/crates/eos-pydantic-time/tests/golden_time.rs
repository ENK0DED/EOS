//! Replays the golden cases of `parity/targets/pydantictime.py`: one small model per
//! date, time, duration and zone annotation, declared here as the target declares it.

mod common;

use std::sync::{Arc, OnceLock};

use common::Registry;
use eos_parity::Error;
use eos_pydantic::schema::{Field, ModelBuilder, Type};
use eos_pydantic_time as pt;

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        let model = |name: &str, annotation: fn() -> Type| {
            ModelBuilder::new(name)
                .field("x", annotation(), Field::required())
                .field(
                    "y",
                    Type::optional(annotation()),
                    Field::default(eos_pydantic::value::Value::None),
                )
        };
        let classes = [
            model("DateTimeField", pt::pendulum_datetime).build(),
            model("DurationField", pt::pendulum_duration).build(),
            model("DateField", pt::pendulum_date).build(),
            model("TimeField", pt::time)
                .field_serializer(&["x", "y"], "_serialize", pt::time_field_serializer())
                .build(),
            model("DatetimeField", pt::datetime).build(),
            model("AwareField", pt::aware_datetime).build(),
            model("UTCField", pt::utc_datetime).build(),
        ];
        registry.add(&classes.iter().collect::<Vec<&Arc<_>>>());
        registry
    })
}

#[test]
fn pendulum_datetime() -> Result<(), Error> {
    common::replay_validate("pydantic/time/pendulum_datetime/validate", registry())
}

#[test]
fn pendulum_duration() -> Result<(), Error> {
    common::replay_validate("pydantic/time/pendulum_duration/validate", registry())
}

#[test]
fn pendulum_date() -> Result<(), Error> {
    common::replay_validate("pydantic/time/pendulum_date/validate", registry())
}

#[test]
fn time() -> Result<(), Error> {
    common::replay_validate("pydantic/time/time/validate", registry())
}

#[test]
fn datetime() -> Result<(), Error> {
    common::replay_validate("pydantic/time/datetime/validate", registry())
}

#[test]
fn aware_datetime() -> Result<(), Error> {
    common::replay_validate("pydantic/time/aware_datetime/validate", registry())
}

#[test]
fn utc_datetime() -> Result<(), Error> {
    common::replay_validate("pydantic/time/utc_datetime/validate", registry())
}

#[test]
fn round_trip() -> Result<(), Error> {
    common::replay_round_trip("pydantic/time/round_trip", registry())
}

#[test]
fn validate_timezone_override() -> Result<(), Error> {
    common::replay_zone_validator(
        "pydantic/time/zones/validate_timezone_override",
        pt::zones::validate_timezone_override,
    )
}

#[test]
fn validate_timezone() -> Result<(), Error> {
    common::replay_zone_validator(
        "pydantic/time/zones/validate_timezone",
        pt::zones::validate_zoneinfo_key,
    )
}
