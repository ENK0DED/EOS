//! Replays the golden cases of `parity/targets/profilemodels.py`: validation, validated
//! assignment, pydantic's dumps and the field descriptions of the profile document models.

mod common;

use std::sync::{Arc, OnceLock};

use common::{Registry, decode, encode};
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_profile::batteryprofile as battery;
use eos_profile::batteryprofileruntime::Interpolation;
use eos_profile::inverterprofile as inverter;
use eos_profile::profilecurve::{CurveInterpolation, OutOfRangeBehavior};
use eos_profile::profilestore::{profile_document, profile_document_of_any, profile_entry};
use eos_profile::pyjson;
use eos_pydantic::model;
use eos_pydantic::schema::{ModelBuilder, ModelClass};
use eos_pydantic::serialize::{self, DumpOptions, SerializationError};
use eos_pydantic::value::{Dict, EnumClass, EnumKind, Int, Value};

/// The models and enums the cases name.
fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        // `_uuid` is random in the reference: the target records no private attributes.
        let mut registry = Registry {
            omit_private: true,
            ..Registry::default()
        };
        registry.add(&[
            battery::units(),
            battery::efficiency_curve(),
            battery::axes(),
            battery::charge_discharge_limit_map(),
            battery::hard_cutoffs(),
            battery::battery_profile_settings(),
            inverter::inverter_efficiency_curve(),
            inverter::power_derating_curve(),
            inverter::inverter_profile_settings(),
            profile_entry(),
        ]);
        for class in [
            CurveInterpolation::class(),
            OutOfRangeBehavior::class(),
            Interpolation::class(),
        ] {
            registry.enums.insert(class.name.clone(), Arc::clone(class));
        }
        // The enums of the target itself (`Level`, `Color`).
        for class in [
            EnumClass::new("Level", EnumKind::IntEnum, vec![("X", Value::from(7_i64))]),
            EnumClass::new("Color", EnumKind::Plain, vec![("RED", Value::from(1_i64))]),
        ] {
            registry.enums.insert(class.name.clone(), class);
        }
        registry
    })
}

fn class(name: &str) -> &'static Arc<ModelClass> {
    registry().model(name)
}

/// `Model.model_validate_json(data)` of a recorded valid document.
fn validated(call: &eos_parity::Call) -> Result<Value, Error> {
    let model = call.arg("model")?.as_str()?;
    let data = call.arg("data")?.as_str()?;
    Ok(model::model_validate_json(class(model), data, None).expect("a valid document"))
}

// --------------------------------------------------------------------------------------
// The replays
// --------------------------------------------------------------------------------------

#[test]
fn validation_of_profile_documents() -> Result<(), Error> {
    common::replay_validate("profile/models/validate", registry())
}

#[test]
fn validated_assignment_to_profile_documents() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("profile/models/assign")?.calls {
        let mut instance = validated(call)?;
        let value = decode(call.arg("value")?, registry());
        let field = call.arg("field")?.as_str()?;
        let result = model::setattr(&mut instance, field, value).map(|()| instance);
        report.add(common::compare_validation(call, result, registry()));
    }
    report.finish();
    Ok(())
}

#[test]
fn pydantic_dumps_of_profile_documents() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("profile/models/dump")?.calls {
        let instance = validated(call)?;
        let indent = call.arg("indent")?.as_optional_usize()?;
        let options = DumpOptions::default();
        let entries = (|| -> Result<[(&str, Golden); 3], SerializationError> {
            Ok([
                (
                    "python",
                    encode(&serialize::model_dump(&instance, &options)?),
                ),
                (
                    "json_mode",
                    encode(&serialize::model_dump_json_mode(&instance, &options)?),
                ),
                (
                    "json",
                    Golden::Str(serialize::model_dump_json(&instance, &options, indent)?),
                ),
            ])
        })();
        match entries {
            Ok(entries) => {
                for (key, value) in entries {
                    report.add(call.compare_result_entry(key, value));
                }
            }
            Err(error) => report.add(call.compare_raised(&error)),
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn json_text_of_dumped_values() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("profile/models/model_dump_json_text")?.calls {
        let value = decode(call.arg("value")?, registry());
        let indent = match decode(call.arg("indent")?, registry()) {
            Value::None => None,
            Value::Int(int) => Some(
                int.to_string()
                    .parse::<usize>()
                    .expect("an indent that a usize holds"),
            ),
            other => panic!("no indent: {}", other.repr()),
        };
        report.add(call.compare_outcome(pyjson::dumps(&value, indent).map(Golden::Str)));
    }
    report.finish();
    Ok(())
}

/// `dump_json_power_of_ten`: the digit limit of `int.__repr__` in `json.dumps`.
#[test]
fn json_text_of_ints_of_many_digits() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("profile/models/dump_json_power_of_ten")?.calls {
        let exponent = u32::try_from(call.arg("exponent")?.as_i64()?).expect("an exponent");
        let mut number = num_bigint::BigInt::from(10).pow(exponent);
        if call.arg("negative")?.as_bool()? {
            number = -number;
        }
        let number = Value::Int(Int::from_big(number));
        let item = if call.arg("as_enum")?.as_bool()? {
            EnumClass::new("Huge", EnumKind::IntEnum, vec![("X", number)]).member("X")
        } else {
            number
        };
        let value = if call.arg("as_key")?.as_bool()? {
            let mut dict = Dict::new();
            dict.insert(item, Value::from(0_i64));
            Value::Dict(dict)
        } else {
            Value::List(vec![item])
        };
        report.add(call.compare_outcome(pyjson::dumps(&value, None).map(Golden::Str)));
    }
    report.finish();
    Ok(())
}

#[test]
fn declarations_match_the_field_descriptions() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("profile/models/describe")?.calls {
        let class = class(call.arg("model")?.as_str()?);
        report.add(call.compare_result(common::describe::description(class)));
    }
    report.finish();
    Ok(())
}

// --------------------------------------------------------------------------------------
// The generic ProfileDocument
// --------------------------------------------------------------------------------------

/// `ProfileDocument`, its three parametrized classes and the target's `OwnDocument`, in the
/// order of `GENERIC_CLASSES`.
fn generic_classes() -> &'static [Arc<ModelClass>] {
    static CLASSES: OnceLock<Vec<Arc<ModelClass>>> = OnceLock::new();
    CLASSES.get_or_init(|| {
        let battery_base = battery::profile_document_of_battery_profile();
        vec![
            Arc::clone(profile_document()),
            Arc::clone(battery_base),
            Arc::clone(inverter::profile_document_of_inverter_profile()),
            Arc::clone(profile_document_of_any()),
            // `class OwnDocument(ProfileDocument[BatteryProfile])` of the target.
            ModelBuilder::new("OwnDocument")
                .module("parity.targets.profilemodels")
                .subclass_of(battery_base)
                .build(),
        ]
    })
}

/// A class of `GENERIC_CLASSES` or `MODELS` by name.
fn any_class(name: &str) -> &'static Arc<ModelClass> {
    generic_classes()
        .iter()
        .find(|class| class.name == name)
        .unwrap_or_else(|| class(name))
}

/// `_generic_input(given, document)` of the target.
fn generic_input(given: &str, document: &Golden) -> Value {
    let document = || document.as_str().expect("a document");
    let validated = |class: &Arc<ModelClass>, text: &str| {
        model::model_validate_json(class, text, None).expect("a valid document")
    };
    match given {
        "battery" => validated(battery::battery_profile_settings(), document()),
        "inverter" => validated(inverter::inverter_profile_settings(), document()),
        "empty dict" => Value::Dict(Dict::new()),
        "dict with a key" => Value::Dict(Dict::from_str_pairs(vec![(
            "a".to_owned(),
            Value::from(1_i64),
        )])),
        "None" => Value::None,
        // `cls()`: validation of no keywords.
        name => model::model_validate(any_class(name), &Value::Dict(Dict::new()), None)
            .expect("an instance without fields"),
    }
}

#[test]
fn generic_profile_document_classes() -> Result<(), Error> {
    let mut report = Report::new();
    let case = Case::load("profile/models/generic_class")?;
    // The order of `[*GENERIC_CLASSES, *MODELS]`: the names of the calls.
    let names: Vec<&str> = case.calls.iter().map(|call| call.label.as_str()).collect();
    for call in &case.calls {
        let class = any_class(call.arg("name")?.as_str()?);
        let subclass_of = names
            .iter()
            .filter(|other| class.inherits(any_class(other)))
            .map(|other| Golden::Str((*other).to_owned()))
            .collect();
        report.add(
            call.compare_result(Golden::map([
                ("name", Golden::Str(class.name.clone())),
                ("qualname", Golden::Str(class.qualified_name().to_owned())),
                (
                    "module",
                    Golden::Str(class.module.clone().unwrap_or_default()),
                ),
                ("repr", Golden::Str(class.repr())),
                (
                    "origin",
                    class
                        .generic_origin
                        .as_ref()
                        .map_or(Golden::Null, |origin| Golden::Str(origin.name.clone())),
                ),
                ("subclass_of", Golden::List(subclass_of)),
                ("describe", common::describe::description(class)),
            ])),
        );
    }
    report.finish();
    Ok(())
}

#[test]
fn validation_by_the_generic_profile_documents() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("profile/models/generic_validate")?.calls {
        let class = any_class(call.arg("model")?.as_str()?);
        let given = generic_input(call.arg("given")?.as_str()?, call.arg("document")?);
        let outcome = match model::model_validate(class, &given, None) {
            Ok(instance) => {
                let Value::Model(result) = &instance else {
                    panic!("not a model: {}", instance.repr());
                };
                // An instance comes back as it is or as a new instance of `class`; it is the
                // input itself where its class is the input's.
                let same = matches!(&given, Value::Model(input) if Arc::ptr_eq(&input.class, &result.class));
                Golden::map([
                    ("type", Golden::Str(result.class.name.clone())),
                    ("same", Golden::Bool(same)),
                    ("ok", common::instance_outcome(&instance, registry())),
                ])
            }
            Err(model::Error::Validation(error)) => {
                Golden::map([("error", common::error_outcome(&error))])
            }
            Err(model::Error::Raised(error)) => panic!("{}: {}", error.class, error.message),
        };
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn equality_of_the_generic_profile_documents() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("profile/models/generic_equal")?.calls {
        let document = call.arg("document")?;
        let left = generic_input(call.arg("left")?.as_str()?, document);
        let right = generic_input(call.arg("right")?.as_str()?, document);
        report.add(call.compare_result(Golden::Bool(eos_pydantic::value::py_eq(&left, &right))));
    }
    report.finish();
    Ok(())
}
