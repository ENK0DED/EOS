//! Helpers of the golden tests: the outcome of a call in the form the targets record.

#![allow(dead_code)]

use std::sync::LazyLock;

use eos_numeric::PyException;
use eos_parity::Value as Golden;
use eos_pydantic_schema::fastapi::{ApiField, get_definitions, get_schema_from_model_field};
use eos_pydantic_schema::{Failure, Json, Object, Registry};
use regex::Regex;

/// The texts of the warnings.
fn warning_list(warnings: &[String]) -> Golden {
    Golden::List(warnings.iter().cloned().map(Golden::Str).collect())
}

/// The text of an error of a class as the targets record it (`error_text`): in the text of
/// `PydanticInvalidForJsonSchema`, the address in a function repr (`<function f at
/// 0x7f...>`) becomes `0x?`, on both sides; every other text is kept whole.
pub fn error_text(class: &str, text: &str) -> String {
    static ADDRESS: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(<function [^ ]+) at 0x[0-9a-f]+>").expect("a valid pattern")
    });
    if class == "PydanticInvalidForJsonSchema" {
        ADDRESS.replace_all(text, "$1 at 0x?>").into_owned()
    } else {
        text.to_owned()
    }
}

/// `{"schema": json.dumps(value), "warnings": [...]}`, or the error of the call with the
/// warnings emitted before it: `{"error": class, "message": text, "warnings": [...]}`. The
/// class is [`PyException::class_name`] and the text the error's `Display`, as the public
/// API gives them.
pub fn outcome(result: Result<(Json, Vec<String>), Failure>) -> Golden {
    match result {
        Ok((json, warnings)) => Golden::map([
            ("schema", Golden::Str(json.dumps())),
            ("warnings", warning_list(&warnings)),
        ]),
        Err(failure) => Golden::map([
            ("error", Golden::Str(failure.class_name().to_owned())),
            (
                "message",
                Golden::Str(error_text(failure.class_name(), &failure.to_string())),
            ),
            ("warnings", warning_list(&failure.warnings)),
        ]),
    }
}

/// FastAPI's `get_definitions` of the fields with `get_schema_from_model_field` of each:
/// `{"fields": [...], "definitions": {...}}` as `outcome` records it.
pub fn definitions_outcome(registry: &Registry, fields: &[ApiField], separate: bool) -> Golden {
    let aliases = vec![None; fields.len()];
    definitions_outcome_with_aliases(registry, fields, separate, &aliases)
}

/// [`definitions_outcome`] with the `field_alias` given to `get_schema_from_model_field`
/// for each field.
pub fn definitions_outcome_with_aliases(
    registry: &Registry,
    fields: &[ApiField],
    separate: bool,
    aliases: &[Option<&str>],
) -> Golden {
    let result = get_definitions(registry, fields, separate).and_then(|defs| {
        let mut schemas = Vec::new();
        for ((field, schema), alias) in fields.iter().zip(&defs.field_schemas).zip(aliases) {
            schemas.push(Json::Object(get_schema_from_model_field(
                field, schema, *alias,
            )?));
        }
        let json = Json::Object(Object::of([
            ("fields", Json::Array(schemas)),
            ("definitions", Json::Object(defs.definitions)),
        ]));
        Ok((json, defs.warnings))
    });
    outcome(result)
}
