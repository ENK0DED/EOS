//! Replays `parity/golden/heatpump/models`: the models of `devices/heatpump.py` as
//! `eos_heatpump::heatpump::classes` declares them.

mod common;

use common::{
    compare_validation, decode_pairs, encode, error_outcome, instance_outcome, registry, value,
};
use eos_coremodel::pydantic::{DumpArgs, model_dump, model_dump_json};
use eos_coremodel::pyjson;
use eos_heatpump::heatpump::classes;
use eos_heatpump::heatpump::{FromInstance, HeatPumpElectricalSettings};
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::model;
use eos_pydantic::schema::Type;
use eos_pydantic::value::{Value, py_eq};

fn str_arg<'a>(call: &'a eos_parity::Call, name: &str) -> Result<&'a str, Error> {
    call.arg(name)?.as_str()
}

fn validated(model_name: &str, data: &Golden) -> Value {
    model::model_validate(registry().model(model_name), &value(data), None).expect("valid data")
}

fn attempt<E: eos_numeric::PyException>(result: Result<Golden, E>) -> Golden {
    common::attempt(result)
}

#[test]
fn validate() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/models/validate")?.calls {
        let class = registry().model(str_arg(call, "model")?);
        let data = call.arg("data")?;
        let result = match str_arg(call, "kind")? {
            "python" => model::model_validate(class, &value(data), None),
            "lax" => model::model_validate(class, &value(data), Some(false)),
            "strict" => model::model_validate(class, &value(data), Some(true)),
            _ => model::model_validate_json(class, data.as_str()?, None),
        };
        report.add(compare_validation(call, result, registry()));
    }
    report.finish();
    Ok(())
}

#[test]
fn validate_each() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/models/validate_each")?.calls {
        let models = call.arg("models")?.as_list()?;
        let datas = call.arg("datas")?.as_list()?;
        let count = call.sweep_count()?;
        let mut outcomes = Vec::with_capacity(count);
        for index in 0..count {
            let class = registry().model(models[index].as_str()?);
            outcomes.push(Golden::Str(
                match model::model_validate(class, &value(&datas[index]), None) {
                    Ok(_) => "ok".to_owned(),
                    Err(error) => error.to_string(),
                },
            ));
        }
        report.add(call.compare_result(Golden::List(outcomes)));
    }
    report.finish();
    Ok(())
}

#[test]
fn validate_repeated() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/models/validate_repeated")?.calls {
        let class = registry().model(str_arg(call, "model")?);
        let mut data = decode_pairs(call.arg("data")?, registry());
        let item = value(call.arg("item")?);
        let count = usize::try_from(call.arg("count")?.as_i64()?).expect("a count");
        let field = str_arg(call, "field")?;
        let kind = str_arg(call, "kind")?;
        let items = if kind == "strict" {
            Value::Tuple(vec![item; count])
        } else {
            Value::List(vec![item; count])
        };
        match data.iter_mut().find(|(name, _)| name == field) {
            Some(entry) => entry.1 = items,
            None => data.push((field.to_owned(), items)),
        }
        let data = Value::Dict(eos_pydantic::value::Dict::from_str_pairs(data));
        let result = match kind {
            "default" => model::model_validate(class, &data, None),
            "lax" => model::model_validate(class, &data, Some(false)),
            "strict" => model::model_validate(class, &data, Some(true)),
            _ => {
                let text = pyjson::dumps(&data, &pyjson::DumpsOptions::default())
                    .expect("the profile is JSON");
                model::model_validate_json(class, &text, None)
            }
        };
        let outcome = match result {
            Ok(_) => Golden::Str("ok".to_owned()),
            Err(model::Error::Validation(error)) => {
                let Value::List(lines) = error.errors() else {
                    panic!("errors() is a list");
                };
                let lines = lines
                    .iter()
                    .map(|line| {
                        let Value::Dict(line) = line else {
                            panic!("a line is a dict")
                        };
                        let get =
                            |key: &str| line.get(&Value::from(key)).cloned().unwrap_or(Value::None);
                        Golden::List(vec![encode(&get("type")), encode(&get("loc"))])
                    })
                    .collect();
                Golden::map([
                    ("str", Golden::Str(error.to_string())),
                    ("lines", Golden::List(lines)),
                ])
            }
            Err(other) => panic!("{other}"),
        };
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn assign() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/models/assign")?.calls {
        let mut instance = validated(str_arg(call, "model")?, call.arg("data")?);
        let assigned = model::setattr(
            &mut instance,
            str_arg(call, "field")?,
            value(call.arg("value")?),
        );
        let mut pairs = match assigned {
            Ok(()) => vec![("ok", Golden::Bool(true))],
            Err(model::Error::Validation(error)) => vec![("error", error_outcome(&error))],
            Err(model::Error::Raised(error)) => panic!("{}: {}", error.class, error.message),
        };
        pairs.push(("state", encode(&instance)));
        report.add(call.compare_result(Golden::map(pairs)));
    }
    report.finish();
    Ok(())
}

#[test]
fn copy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/models/copy")?.calls {
        let name = str_arg(call, "model")?;
        let first = validated(name, call.arg("data")?);
        let second = validated(name, call.arg("data")?);
        let update = decode_pairs(call.arg("update")?, registry());
        let copied = model::model_copy(&first, Some(update), false);
        let uuid = |instance: &Value| match instance {
            Value::Model(model) => model.private.as_ref().map(|private| {
                Value::Tuple(private.iter().map(|(_, value)| value.clone()).collect())
            }),
            _ => None,
        };
        report.add(call.compare_result(Golden::map([
            ("twice", Golden::Bool(py_eq(&first, &second))),
            ("copy", Golden::Bool(py_eq(&copied, &first))),
            ("state", encode(&copied)),
            (
                "uuid_kept",
                Golden::Bool(match (uuid(&copied), uuid(&first)) {
                    (Some(a), Some(b)) => py_eq(&a, &b),
                    _ => false,
                }),
            ),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn construct() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/models/construct")?.calls {
        let class = registry().model(str_arg(call, "model")?);
        let values = decode_pairs(call.arg("values")?, registry());
        let instance = model::model_construct(class, values).expect("no factory raises");
        report.add(call.compare_result(instance_outcome(&instance, registry())));
    }
    report.finish();
    Ok(())
}

#[test]
fn dump() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/models/dump")?.calls {
        let instance = validated(str_arg(call, "model")?, call.arg("data")?);
        let json_mode = DumpArgs {
            json_mode: true,
            ..DumpArgs::default()
        };
        report.add(call.compare_result(Golden::map([
            (
                "python",
                attempt(model_dump(&instance, &DumpArgs::default()).map(|v| encode(&v))),
            ),
            (
                "json_mode",
                attempt(model_dump(&instance, &json_mode).map(|v| encode(&v))),
            ),
            (
                "json",
                attempt(model_dump_json(&instance, &DumpArgs::default(), None).map(Golden::Str)),
            ),
            (
                "repr",
                attempt(Ok::<_, eos_coremodel::error::PyError>(Golden::Str(
                    instance.repr(),
                ))),
            ),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn declarations_match_the_field_descriptions() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/models/describe")?.calls {
        let class = registry().model(str_arg(call, "model")?);
        report.add(call.compare_result(common::describe::description(class)));
    }
    report.finish();
    Ok(())
}

/// The values of the `HeatPumpPresetId` literal, in their order.
#[test]
fn preset_ids() -> Result<(), Error> {
    let mut report = Report::new();
    let Type::Literal(values) = classes::heat_pump_preset_id() else {
        panic!("HeatPumpPresetId is a Literal");
    };
    let ids: Vec<Golden> = values
        .iter()
        .map(|value| match value {
            Value::Str(id) => Golden::Str(id.clone()),
            other => panic!("a str literal, not {other:?}"),
        })
        .collect();
    for call in &Case::load("heatpump/models/preset_ids")?.calls {
        report.add(call.compare_result(Golden::List(ids.clone())));
    }
    report.finish();
    Ok(())
}

#[test]
fn startup_modelled() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/models/startup_modelled")?.calls {
        let data = value(call.arg("data")?);
        let instance = match data {
            Value::Model(_) => data,
            other => model::model_validate(classes::heat_pump_electrical_settings(), &other, None)
                .expect("valid settings"),
        };
        let settings = HeatPumpElectricalSettings::from_instance(&instance).expect("floats");
        report.add(call.compare_result(Golden::Bool(settings.startup_modelled())));
    }
    report.finish();
    Ok(())
}

#[test]
fn hashable() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/models/hashable")?.calls {
        let first = value(call.arg("value")?);
        let second = value(call.arg("value")?);
        let hash = eos_coremodel::pydantic::model_hash(&first);
        let copied = model::model_copy(&first, None, false);
        let copy_hash = eos_coremodel::pydantic::model_hash(&copied);
        let twin_hash = eos_coremodel::pydantic::model_hash(&second);
        let outcome = match (hash, copy_hash, twin_hash) {
            (Ok(hash), Ok(copy_hash), Ok(twin_hash)) => Golden::map(vec![
                ("hash", Golden::Str("int".to_owned())),
                ("copy_same_hash", Golden::Bool(copy_hash == hash)),
                ("twin_same_hash", Golden::Bool(twin_hash == hash)),
                ("twin_equal", Golden::Bool(py_eq(&second, &first))),
            ]),
            (Err(error), ..) | (_, Err(error), _) | (.., Err(error)) => {
                Golden::Str(format!("{}: {}", error.class, error.message))
            }
        };
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}
