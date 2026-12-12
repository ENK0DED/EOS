//! Replays the golden cases of `parity/targets/thermalmodels.py`: validation, errors,
//! dumps and field descriptions of the thermal models and the sample quality.

mod common;

use std::sync::{Arc, OnceLock};

use common::{Registry, encode};
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::schema::{Config, Default, Extra, Field, ModelBuilder, ModelClass};
use eos_pydantic::value::Value;
use eos_thermal::{quality, thermaldistribution as td, thermalmodels as tm};

/// `DistributionField` of the target: the discriminated union as a field.
fn distribution_field() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("DistributionField")
            .config(Config {
                extra: Extra::Forbid,
                allow_inf_nan: false,
                frozen: true,
                ..Config::default()
            })
            .field(
                "distribution",
                td::thermal_distribution_settings(),
                Field::required().discriminator("kind"),
            )
            .build()
    })
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add(&[
            tm::thermal_model(),
            tm::thermal_rc2_parameters(),
            tm::thermal_building_rc2_parameters(),
            tm::thermal_observation(),
            tm::thermal_state(),
            tm::thermal_comfort_band(),
            tm::temperature_interval(),
            tm::thermal_plan(),
            quality::sample_quality(),
            quality::measurement_sample(),
            td::distribution_temperature_bounds_model(),
            td::direct_distribution_settings(),
            td::air_fan_level(),
            td::air_distribution_settings(),
            td::water_buffer_settings(),
            td::water_distribution_settings(),
            distribution_field(),
            td::distribution_step_result(),
            eos_thermal::thermallearning::thermal_fit_result(),
            eos_thermal::thermaldistributionlearning::thermal_emitter_estimate(),
        ]);
        registry
    })
}

fn optional_str(text: Option<&String>) -> Golden {
    text.map_or(Golden::Null, |text| Golden::Str(text.clone()))
}

fn optional_value(value: Option<&Value>) -> Golden {
    value.map_or(Golden::Null, encode)
}

/// What `describe` of the target records, from a declaration.
fn description(class: &ModelClass) -> Golden {
    let fields = class
        .fields
        .iter()
        .map(|field| {
            let info = &field.field;
            let (required, default, factory) = match &info.default {
                Default::Required => (true, Golden::Null, Golden::Null),
                Default::Value(value) => (false, encode(value), Golden::Null),
                Default::Factory(func, _) => (false, Golden::Null, encode(&func())),
            };
            Golden::map([
                ("name", Golden::Str(field.name.clone())),
                ("required", Golden::Bool(required)),
                ("default", default),
                ("factory", factory),
                ("alias", optional_str(info.alias.as_ref())),
                (
                    "validation_alias",
                    Golden::List(
                        info.validation_alias
                            .iter()
                            .cloned()
                            .map(Golden::Str)
                            .collect(),
                    ),
                ),
                (
                    "serialization_alias",
                    optional_str(info.serialization_alias.as_ref()),
                ),
                ("title", optional_str(info.title.as_ref())),
                ("description", optional_str(info.description.as_ref())),
                ("examples", optional_value(info.examples.as_ref())),
                ("deprecated", optional_str(info.deprecated.as_ref())),
                (
                    "json_schema_extra",
                    optional_value(info.json_schema_extra.as_ref()),
                ),
                ("exclude", Golden::Bool(info.exclude)),
                ("frozen", Golden::Bool(info.frozen)),
                ("repr", Golden::Bool(info.repr)),
            ])
        })
        .collect();
    let defaults = Config::default();
    let config = &class.config;
    let mut entries: Vec<(&str, Golden)> = Vec::new();
    if config.extra != defaults.extra {
        let extra = match config.extra {
            Extra::Forbid => "forbid",
            Extra::Allow => "allow",
            Extra::Ignore => "ignore",
        };
        entries.push(("extra", Golden::Str(extra.into())));
    }
    for (key, value, default) in [
        ("frozen", config.frozen, defaults.frozen),
        (
            "allow_inf_nan",
            config.allow_inf_nan,
            defaults.allow_inf_nan,
        ),
        ("strict", config.strict, defaults.strict),
    ] {
        if value != default {
            entries.push((key, Golden::Bool(value)));
        }
    }
    Golden::map([
        ("fields", Golden::List(fields)),
        ("computed", Golden::List(Vec::new())),
        ("config", Golden::map(entries)),
    ])
}

/// The reason the replay skips a subclass instance passed to its base model.
const SUBCLASS_REASON: &str = "eos-pydantic takes a model instance as it is only for the same \
     class (model_core in eos-pydantic/src/model.rs), where pydantic also takes an instance of \
     a subclass; waiting on eos-pydantic";

/// The calls that pass a `TemperatureInterval` to its base `ThermalComfortBand`.
const SUBCLASS_INSTANCES: [(&str, &str); 2] = [
    (
        "ThermalComfortBand UTC python TemperatureInterval instance",
        SUBCLASS_REASON,
    ),
    (
        "ThermalComfortBand UTC strict TemperatureInterval instance",
        SUBCLASS_REASON,
    ),
];

#[test]
fn validation_of_thermal_models() -> Result<(), Error> {
    common::replay_validate_skipping("thermalmodels/validate", registry(), &SUBCLASS_INSTANCES)
}

#[test]
fn declarations_match_the_field_descriptions() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermalmodels/describe")?.calls {
        let class = registry().model(call.arg("model")?.as_str()?);
        report.add(call.compare_result(description(class)));
    }
    report.finish();
    Ok(())
}
