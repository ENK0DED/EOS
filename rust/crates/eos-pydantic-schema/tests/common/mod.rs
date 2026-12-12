//! Helpers of the golden tests: the outcome of a call in the form the targets record.

#![allow(dead_code)]

use eos_parity::Value as Golden;
use eos_pydantic_schema::fastapi::{ApiField, get_definitions, get_schema_from_model_field};
use eos_pydantic_schema::{Json, Object, Registry, SchemaError};

/// The texts of the warnings.
fn warning_list(warnings: &[String]) -> Golden {
    Golden::List(warnings.iter().cloned().map(Golden::Str).collect())
}

/// `{"schema": json.dumps(value), "warnings": [...]}`, or the error of the call:
/// `{"error": class, "message": text, "warnings": []}`. The ported functions return no
/// warnings with an error; pydantic's error cases emit none before it.
pub fn outcome(result: Result<(Json, Vec<String>), SchemaError>) -> Golden {
    match result {
        Ok((json, warnings)) => Golden::map([
            ("schema", Golden::Str(json.dumps())),
            ("warnings", warning_list(&warnings)),
        ]),
        Err(error) => {
            let class = match &error {
                SchemaError::InvalidForJsonSchema(_) => "PydanticInvalidForJsonSchema",
                other => panic!("an error the targets do not record: {other}"),
            };
            let SchemaError::InvalidForJsonSchema(message) = error else {
                unreachable!()
            };
            Golden::map([
                ("error", Golden::Str(class.to_owned())),
                ("message", Golden::Str(message)),
                ("warnings", Golden::List(Vec::new())),
            ])
        }
    }
}

/// FastAPI's `get_definitions` of the fields with `get_schema_from_model_field` of each:
/// `{"fields": [...], "definitions": {...}}` as `outcome` records it.
pub fn definitions_outcome(registry: &Registry, fields: &[ApiField], separate: bool) -> Golden {
    let result = get_definitions(registry, fields, separate).and_then(|defs| {
        let mut schemas = Vec::new();
        for (field, schema) in fields.iter().zip(&defs.field_schemas) {
            schemas.push(Json::Object(get_schema_from_model_field(field, schema)?));
        }
        let json = Json::Object(Object::of([
            ("fields", Json::Array(schemas)),
            ("definitions", Json::Object(defs.definitions)),
        ]));
        Ok((json, defs.warnings))
    });
    outcome(result)
}
