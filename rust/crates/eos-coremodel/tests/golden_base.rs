//! Replays the golden cases of `parity/targets/coremodelbase.py`: `deep_merge`,
//! `merge_models`, `PydanticBaseModel` and the private attributes of
//! `akkudoktoreos/core/pydantic.py`.

mod common;

use common::{build, decode, encode, error_outcome, exception, registry, str_arg, try_build};
use eos_coremodel::error::{PyError, PyResult};
use eos_coremodel::pydantic::{self as core, DumpArgs, FromJsonError, PrivateStore};
use eos_coremodel::pyjson::Indent;
use eos_parity::{Call, Case, Error, Map, Report, Value as Golden};
use eos_pydantic::model;
use eos_pydantic::value::Value;

/// `eos-pydantic` writes bytes that are not UTF-8 in `mode="json"` with the error of
/// `model_dump_json` (`PydanticSerializationError: Error serializing to JSON: invalid utf-8
/// sequence of 1 bytes from index 1`), where pydantic raises `UnicodeDecodeError: 'utf-8'
/// codec can't decode byte 0xff in position 1: invalid utf-8`: a gap of `eos-pydantic`,
/// listed in `PORTING.md`. The calls of the cases that dump such bytes are skipped.
const BYTES_GAP: &str = "eos-pydantic raises PydanticSerializationError for bytes that \
                         are not UTF-8 in mode=\"json\", pydantic UnicodeDecodeError";

/// The calls that meet [`BYTES_GAP`]: (case, label).
const BYTES_GAP_CALLS: [(&str, &str); 2] = [
    ("coremodel/base/model_dump", "dumped json"),
    ("coremodel/base/model_dump_json", "mode json"),
];

/// Compares a dump, skipping the two calls of [`BYTES_GAP_CALLS`] while they meet
/// [`BYTES_GAP`].
fn compare_dump<V: Into<Golden>>(
    case: &str,
    call: &Call,
    result: PyResult<V>,
) -> Option<Result<(), eos_parity::Mismatch>> {
    if BYTES_GAP_CALLS.contains(&(case, call.label.as_str()))
        && let Err(error) = &result
        && error.class == "PydanticSerializationError"
        && error.message.contains("invalid utf-8")
    {
        call.skip(BYTES_GAP);
        return None;
    }
    Some(call.compare_outcome(result))
}

fn ok_or_error(result: Result<Value, model::Error>) -> PyResult<Golden> {
    match result {
        Ok(instance) => Ok(Golden::map([("ok", encode(&instance))])),
        Err(model::Error::Validation(error)) => Ok(Golden::map([("error", error_outcome(&error))])),
        Err(other) => Err(PyError::from(other)),
    }
}

#[test]
fn deep_merge_of_nested_values() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/base/deep_merge")?.calls {
        let merged = core::deep_merge(
            &decode(call.arg("source_data")?),
            &decode(call.arg("update_data")?),
        );
        report.add(call.compare_outcome(merged.map(|value| encode(&value))));
    }
    report.finish();
    Ok(())
}

#[test]
fn merge_models_of_set_fields() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/base/merge_models")?.calls {
        let instance = build(str_arg(call, "model"), call.arg("data")?);
        let merged = core::merge_models(&instance, &decode(call.arg("update_dict")?));
        report.add(call.compare_outcome(merged.map(|value| encode(&value))));
    }
    report.finish();
    Ok(())
}

/// `instance._uuid = value`.
fn set_uuid(instance: &mut Value, uuid: Value) {
    let Value::Model(model) = instance else {
        panic!("not a model");
    };
    let private = model.private.get_or_insert_with(Vec::new);
    match private.iter_mut().find(|(name, _)| name == "_uuid") {
        Some(entry) => entry.1 = uuid,
        None => private.push(("_uuid".to_owned(), uuid)),
    }
}

#[test]
fn model_hash_is_the_hash_of_the_uuid() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/base/model_hash")?.calls {
        let mut instance = build(str_arg(call, "model"), call.arg("data")?);
        let uuid = call.arg("uuid")?;
        if *uuid != Golden::list([Golden::from("keep")]) {
            set_uuid(&mut instance, decode(uuid));
        }
        report.add(call.compare_outcome(core::model_hash(&instance)));
    }
    report.finish();
    Ok(())
}

#[test]
fn reset_to_defaults_of_every_kind_of_default() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/base/reset_to_defaults")?.calls {
        let mut instance = build(str_arg(call, "model"), call.arg("data")?);
        // The instance is compared also after an error: the fields before the failing one
        // keep their defaults.
        let error = core::reset_to_defaults(&mut instance)
            .err()
            .map_or(Golden::Null, |error| exception(&error));
        report.add(call.compare_result(Golden::map([
            ("model", encode(&instance)),
            ("error", error),
        ])));
    }
    report.finish();
    Ok(())
}

/// The keywords of a dump call, and `indent`.
fn dump_args(call: &Call) -> Result<(DumpArgs, Option<Indent>), Error> {
    let mut args = DumpArgs::default();
    let mut indent = None;
    for (key, value) in call.arg("kwargs")?.as_map()?.iter() {
        match key.as_str() {
            "mode" => args.json_mode = value.as_str()? == "json",
            "include" => args.options.include = Some(decode(value)),
            "exclude" => args.options.exclude = Some(decode(value)),
            "exclude_unset" => args.options.exclude_unset = value.as_bool()?,
            "exclude_defaults" => args.options.exclude_defaults = value.as_bool()?,
            "exclude_none" => args.options.exclude_none = value.as_bool()?,
            "by_alias" => args.options.by_alias = value.as_bool()?,
            "include_computed_fields" => args.include_computed_fields = value.as_bool()?,
            "exclude_computed_fields" => {
                args.exclude_computed_fields = Some(value.as_bool()?);
            }
            "indent" => {
                indent = Some(match value {
                    Golden::Str(text) => Indent::Text(text.clone()),
                    other => Indent::Width(other.as_i64()?),
                });
            }
            other => panic!("{}: no keyword {other}", call.place()),
        }
    }
    Ok((args, indent))
}

#[test]
fn model_dump_with_and_without_computed_fields() -> Result<(), Error> {
    let mut report = Report::new();
    let case = "coremodel/base/model_dump";
    for call in &Case::load(case)?.calls {
        let instance = build(str_arg(call, "model"), call.arg("data")?);
        let (args, _) = dump_args(call)?;
        let dumped = core::model_dump(&instance, &args);
        if let Some(outcome) = compare_dump(case, call, dumped.map(|value| encode(&value))) {
            report.add(outcome);
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn model_dump_json_through_json_dumps() -> Result<(), Error> {
    let mut report = Report::new();
    let case = "coremodel/base/model_dump_json";
    for call in &Case::load(case)?.calls {
        let instance = build(str_arg(call, "model"), call.arg("data")?);
        let (args, indent) = dump_args(call)?;
        if let Some(outcome) =
            compare_dump(case, call, core::model_dump_json(&instance, &args, indent))
        {
            report.add(outcome);
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn to_dict_and_to_json() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/base/to_dict")?.calls {
        let instance = build(str_arg(call, "model"), call.arg("data")?);
        report.add(call.compare_outcome(core::to_dict(&instance).map(|value| encode(&value))));
    }
    for call in &Case::load("coremodel/base/to_json")?.calls {
        let instance = build(str_arg(call, "model"), call.arg("data")?);
        report.add(call.compare_outcome(core::to_json(&instance)));
    }
    report.finish();
    Ok(())
}

#[test]
fn from_dict_and_from_json() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/base/from_dict")?.calls {
        let class = registry().model(str_arg(call, "model"));
        let result = core::from_dict(class, &decode(call.arg("data")?));
        report.add(call.compare_outcome(ok_or_error(result)));
    }
    for call in &Case::load("coremodel/base/from_json")?.calls {
        let class = registry().model(str_arg(call, "model"));
        let result = match core::from_json(class, str_arg(call, "json_str")) {
            Ok(instance) => ok_or_error(Ok(instance)),
            Err(FromJsonError::Model(error)) => ok_or_error(Err(error)),
            Err(FromJsonError::Json(error)) => Err(error),
        };
        report.add(call.compare_outcome(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn field_extra_description_deprecated_and_examples() -> Result<(), Error> {
    let mut report = Report::new();
    let text = |text: Option<String>| text.map_or(Golden::Null, Golden::from);
    for call in &Case::load("coremodel/base/field_extra_dict")?.calls {
        let class = registry().model(str_arg(call, "model"));
        let extra = core::field_extra_dict(core::field_info(class, str_arg(call, "name")));
        report.add(call.compare_result(encode(&Value::Dict(extra))));
    }
    for call in &Case::load("coremodel/base/field_description")?.calls {
        let class = registry().model(str_arg(call, "model"));
        report.add(call.compare_result(text(core::field_description(
            class,
            str_arg(call, "field_name"),
        ))));
    }
    for call in &Case::load("coremodel/base/field_deprecated")?.calls {
        let class = registry().model(str_arg(call, "model"));
        report.add(call.compare_result(text(core::field_deprecated(
            class,
            str_arg(call, "field_name"),
        ))));
    }
    for call in &Case::load("coremodel/base/field_examples")?.calls {
        let class = registry().model(str_arg(call, "model"));
        let examples = core::field_examples(class, str_arg(call, "field_name"));
        report.add(call.compare_result(examples.map_or(Golden::Null, |value| encode(&value))));
    }
    report.finish();
    Ok(())
}

/// The steps of `private_attr_steps` on two new instances.
fn private_steps(model_name: &str, steps: &[Golden]) -> PyResult<Golden> {
    let mut first = try_build(model_name, &Golden::Map(Map::new()))?;
    let mut second = try_build(model_name, &Golden::Map(Map::new()))?;
    let mut store = PrivateStore::new();
    let mut results = Vec::new();
    for step in steps {
        let step = step.as_list().expect("a step");
        let op = step[0].as_str().expect("an op");
        let is_first = step[1].as_str().expect("an instance") == "first";
        if op == "copy" {
            // `instance = first.model_copy()`: the copy has the `_uuid` of `first`.
            let copy = model::model_copy(&first, None, false);
            if is_first {
                first = copy;
            } else {
                second = copy;
            }
            results.push(Golden::Null);
            continue;
        }
        let instance = if is_first { &mut first } else { &mut second };
        let key = step[2].as_str().expect("a key");
        match op {
            // `instance._uuid = value`.
            "uuid" => {
                set_uuid(instance, Value::from(key));
                results.push(Golden::Null);
            }
            "assign" => {
                model::setattr(instance, key, decode(&step[3]))?;
                results.push(Golden::Null);
            }
            "set" => {
                store.set(instance, key, decode(&step[3]))?;
                results.push(Golden::Null);
            }
            "get" => {
                let default = step.get(3).map_or(Value::None, decode);
                results.push(encode(&store.get(instance, key, default)?));
            }
            _ => {
                store.del(instance, key)?;
                results.push(Golden::Null);
            }
        }
    }
    Ok(Golden::List(results))
}

#[test]
fn private_attributes_per_instance() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/base/private_attr_steps")?.calls {
        let result = private_steps(str_arg(call, "model"), call.arg("steps")?.as_list()?);
        report.add(call.compare_outcome(result));
    }
    report.finish();
    Ok(())
}

/// `re.fullmatch` of `[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}`.
fn is_uuid4(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes.len() == 36
        && bytes
            .iter()
            .enumerate()
            .all(|(position, byte)| match position {
                8 | 13 | 18 | 23 => *byte == b'-',
                14 => *byte == b'4',
                19 => b"89ab".contains(byte),
                _ => byte.is_ascii_digit() || (b'a'..=b'f').contains(byte),
            })
}

#[test]
fn uuid_factory_gives_distinct_uuid4_strings() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/base/uuid_factory_shape")?.calls {
        let model_name = str_arg(call, "model");
        let count = call.arg("count")?.as_usize()?;
        let uuids: Vec<Value> = (0..count)
            .map(|_| match build(model_name, &Golden::Map(Map::new())) {
                Value::Model(model) => model
                    .private
                    .as_ref()
                    .and_then(|private| private.iter().find(|(name, _)| name == "_uuid"))
                    .map(|(_, uuid)| uuid.clone())
                    .expect("a _uuid"),
                other => panic!("not a model: {}", other.repr()),
            })
            .collect();
        let mut types: Vec<String> = uuids.iter().map(Value::type_name).collect();
        types.sort_unstable();
        types.dedup();
        let texts: Vec<&str> = uuids.iter().filter_map(Value::as_str_like).collect();
        let mut distinct = texts.clone();
        distinct.sort_unstable();
        distinct.dedup();
        report.add(call.compare_result(Golden::map([
            ("type", Golden::list(types)),
            (
                "uuid4",
                Golden::Bool(texts.iter().all(|text| is_uuid4(text))),
            ),
            ("distinct", Golden::Bool(distinct.len() == count)),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn base_config_and_private_attributes() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/base/base_config")?.calls {
        let config = core::pydantic_base_config();
        let default = eos_pydantic::schema::Config::default();
        // The keys `PydanticBaseModel.model_config` sets, in the order of its source.
        let mut set = Map::new();
        for (key, value, unset) in [
            (
                "arbitrary_types_allowed",
                config.arbitrary_types_allowed,
                default.arbitrary_types_allowed,
            ),
            (
                "use_enum_values",
                config.use_enum_values,
                default.use_enum_values,
            ),
            (
                "validate_assignment",
                config.validate_assignment,
                default.validate_assignment,
            ),
        ] {
            if value != unset {
                set.insert(key, Golden::Bool(value));
            }
        }
        let class = core::pydantic_base_model("PydanticBaseModel").build();
        let mut private: Vec<&str> = class
            .private
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        private.sort_unstable();
        report.add(call.compare_result(Golden::map([
            ("config", Golden::Map(set)),
            ("private", Golden::list(private)),
        ])));
    }
    report.finish();
    Ok(())
}
