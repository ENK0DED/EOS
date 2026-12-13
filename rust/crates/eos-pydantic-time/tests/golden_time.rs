//! Replays the golden cases of `parity/targets/pydantictime.py`: one small model per
//! date, time, duration and zone annotation, declared here as the target declares it.

mod common;

use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use common::Registry;
use eos_parity::Error;
use eos_pydantic::schema::{Field, ModelBuilder, Type};
use eos_pydantic::value::{ModelInstance, Value};
use eos_pydantic_time as pt;

/// A model of two zone names, `x` required, checked by the field validator `check`.
fn zone_model(
    name: &str,
    validator: eos_pydantic::schema::FieldValidatorFn,
) -> Arc<eos_pydantic::schema::ModelClass> {
    ModelBuilder::new(name)
        .field("x", Type::optional(Type::Str), Field::required())
        .field(
            "y",
            Type::optional(Type::Str),
            Field::default(eos_pydantic::value::Value::None),
        )
        .field_validator(&["x", "y"], "check", validator)
        .build()
}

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
        let pendulum_datetime = model("DateTimeField", pt::pendulum_datetime).build();
        let datetime = model("DatetimeField", pt::datetime).build();
        let nested = ModelBuilder::new("NestedField")
            .field("x", Type::Model(datetime.clone()), Field::required())
            .field(
                "y",
                Type::optional(Type::Model(pendulum_datetime.clone())),
                Field::default(eos_pydantic::value::Value::None),
            )
            .build();
        let classes = [
            pendulum_datetime,
            model("DurationField", pt::pendulum_duration).build(),
            model("DateField", pt::pendulum_date).build(),
            model("TimeField", pt::time).build(),
            ModelBuilder::new("TimeListField")
                .field("x", Type::list(pt::time()), Field::required())
                .field(
                    "y",
                    Type::optional(Type::dict(Type::Str, pt::time())),
                    Field::default(eos_pydantic::value::Value::None),
                )
                .build(),
            datetime,
            model("AwareField", pt::aware_datetime).build(),
            model("UTCField", pt::utc_datetime).build(),
            model("IntOrDatetimeField", || {
                Type::Union(vec![Type::Int, pt::datetime()])
            })
            .build(),
            zone_model(
                "ZoneOverrideField",
                pt::zones::timezone_override_validator(),
            ),
            zone_model("ZoneKeyField", pt::zones::zoneinfo_key_validator()),
            ModelBuilder::new("AnyField")
                .field("x", Type::Any, Field::required())
                .build(),
            nested,
            // `CountField`: a plain serializer that returns how often it ran.
            ModelBuilder::new("CountField")
                .field("x", pt::datetime(), Field::required())
                .field_serializer(&["x"], "count", |_: &ModelInstance, _: &Value| {
                    Value::from(common::SERIALIZER_CALLS.fetch_add(1, Ordering::SeqCst) + 1)
                })
                .build(),
            // `Secret`: a serializer that replaces any value with "masked".
            ModelBuilder::new("Secret")
                .field("x", Type::Any, Field::required())
                .field_serializer(&["x"], "mask", |_: &ModelInstance, _: &Value| {
                    Value::Str("masked".into())
                })
                .build(),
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
fn int_or_datetime() -> Result<(), Error> {
    common::replay_validate("pydantic/time/int_or_datetime/validate", registry())
}

#[test]
fn zone_override_field() -> Result<(), Error> {
    common::replay_validate("pydantic/time/zone_override_field/validate", registry())
}

#[test]
fn zone_key_field() -> Result<(), Error> {
    common::replay_validate("pydantic/time/zone_key_field/validate", registry())
}

#[test]
fn nested_field() -> Result<(), Error> {
    common::replay_validate("pydantic/time/nested_field/validate", registry())
}

#[test]
fn field_serializer_dumps() -> Result<(), Error> {
    common::replay_dumps("pydantic/time/field_serializer/dumps", registry())
}

#[test]
fn time_list_all_dumps() -> Result<(), Error> {
    common::replay_all_dumps("pydantic/time/time_list/all_dumps", registry())
}

#[test]
fn construct_all_dumps() -> Result<(), Error> {
    common::replay_all_dumps("pydantic/time/construct/all_dumps", registry())
}

/// The annotation of this crate whose class has the `__qualname__` `name`.
fn annotation_named(name: &str) -> Type {
    match name {
        "DateTime" => pt::pendulum_datetime(),
        "Duration" => pt::pendulum_duration(),
        "Date" => pt::pendulum_date(),
        "Time" => pt::time(),
        "datetime" => pt::datetime(),
        "AwareDatetime" => pt::aware_datetime(),
        other => panic!("no annotation {other:?}"),
    }
}

#[test]
fn annotation_class_repr() -> Result<(), Error> {
    common::replay_annotation_class_repr("pydantic/time/annotation_class_repr", annotation_named)
}

#[test]
fn value_class_repr() -> Result<(), Error> {
    common::replay_value_class_repr("pydantic/time/value_class_repr", registry())
}

#[test]
fn values_equal() -> Result<(), Error> {
    common::replay_values_equal("pydantic/time/values_equal", registry())
}

#[test]
fn equal() -> Result<(), Error> {
    common::replay_equal("pydantic/time/equal", registry())
}

#[test]
fn any_field_dumps() -> Result<(), Error> {
    common::replay_dumps("pydantic/time/any_field/dumps", registry())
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
