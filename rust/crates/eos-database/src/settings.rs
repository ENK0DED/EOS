//! `DatabaseCommonSettings` and `database_providers` of `core/database.py`, on
//! `eos-pydantic`.

use std::sync::{Arc, OnceLock};

use eos_pydantic::schema::{Field, FieldValidatorFn, ModelBuilder, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, Value};

use crate::backend::DatabaseConfig;
use crate::error::{DbError, DbResult};

/// `database_providers`.
pub const DATABASE_PROVIDERS: [&str; 3] = ["LMDB", "SQLite", "NoDB"];

/// `DatabaseCommonSettings.__doc__`.
const DOC: &str = "Configuration model for database settings.

    Attributes:
        provider: Optional provider identifier (e.g. \"LMDB\").
        max_records_in_memory: Maximum records kept in memory before auto-save.
        auto_save: Whether to auto-save when threshold exceeded.
        batch_size: Batch size for batch operations.
    ";

/// `json_schema_extra={"description": ..., "examples": [...]}`.
fn extra(description: &str, examples: Vec<Value>) -> Value {
    Value::Dict(Dict::from_str_pairs(vec![
        ("description".to_owned(), Value::from(description)),
        ("examples".to_owned(), Value::List(examples)),
    ]))
}

fn optional_int() -> Type {
    Type::Optional(Box::new(Type::Int))
}

/// `repr(database_providers)`.
fn providers_repr() -> String {
    let items: Vec<String> = DATABASE_PROVIDERS
        .iter()
        .map(|provider| format!("'{provider}'"))
        .collect();
    format!("[{}]", items.join(", "))
}

/// `DatabaseCommonSettings`: `SettingsBaseModel` is `PydanticBaseModel` with the class
/// variable `config` (no field), and `model_config = {"validate_assignment": True}`
/// merges into the configuration of `PydanticBaseModel`, which has it already.
// WAITING (configabc): `SettingsBaseModel` of `config/configabc.py`; until it is ported
// the model derives from `PydanticBaseModel` directly, as the class variable makes no
// difference to pydantic.
pub fn database_common_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(build)
}

fn build() -> Arc<ModelClass> {
    let builder: ModelBuilder =
        eos_coremodel::pydantic::pydantic_base_model("DatabaseCommonSettings")
            .module("akkudoktoreos.core.database")
            .doc(DOC);
    builder
        .field(
            "provider",
            Type::Optional(Box::new(Type::Str)),
            Field::default(Value::None).json_schema_extra(extra(
                "Database provider id of provider to be used.",
                vec![Value::from("LMDB")],
            )),
        )
        .field(
            "compression_level",
            Type::Int,
            Field::default(9).ge(0).le(9).json_schema_extra(extra(
                "Compression level for database record data.",
                vec![Value::from(0), Value::from(9)],
            )),
        )
        .field(
            "initial_load_window_h",
            optional_int(),
            Field::default(Value::None).ge(0).json_schema_extra(extra(
                "Specifies the default duration of the initial load window when \
                 loading records from the database, in hours. \
                 If set to None, the full available range is loaded. \
                 The window is centered around the current time by default, \
                 unless a different center time is specified. \
                 Different database namespaces may define their own default windows.",
                vec![Value::from("48"), Value::from("None")],
            )),
        )
        .field(
            "keep_duration_h",
            optional_int(),
            Field::default(Value::None).ge(0).json_schema_extra(extra(
                "Default maximum duration records shall be kept in database [hours, none].\n\
                 None indicates forever. Database namespaces may have diverging definitions.",
                vec![Value::from(48), Value::from("none")],
            )),
        )
        .field(
            "autosave_interval_sec",
            optional_int(),
            Field::default(10).ge(5).json_schema_extra(extra(
                "Automatic saving interval [seconds].\nSet to None to disable automatic saving.",
                vec![Value::from(5)],
            )),
        )
        .field(
            "compaction_interval_sec",
            optional_int(),
            Field::default(3600).ge(0).json_schema_extra(extra(
                "Interval in between automatic tiered compaction runs [seconds].\n\
                 Compaction downsamples old records to reduce storage while retaining \
                 coverage. Set to None to disable automatic compaction.",
                vec![Value::from(3600)],
            )),
        )
        .field(
            "batch_size",
            Type::Int,
            Field::default(100).json_schema_extra(extra(
                "Number of records to process in batch operations.",
                vec![Value::from(100)],
            )),
        )
        .computed_field(
            "providers",
            Type::List(Box::new(Type::Str)),
            Some("Return available database provider ids."),
            |_| Value::List(DATABASE_PROVIDERS.iter().map(|p| Value::from(*p)).collect()),
        )
        .field_validator(
            &["provider"],
            "validate_provider",
            FieldValidatorFn::After(Arc::new(|value, _| match value {
                Value::None => Ok(Value::None),
                Value::Str(text) if DATABASE_PROVIDERS.contains(&text.as_str()) => {
                    Ok(value.clone())
                }
                other => Err(FnError::Value(format!(
                    "Provider '{}' is not a valid database provider: {}.",
                    other.as_str_like().unwrap_or_default(),
                    providers_repr()
                ))),
            })),
        )
        .build()
}

/// The fields of a `DatabaseCommonSettings` instance as the database code reads them.
///
/// # Errors
///
/// `TypeError` if the value is not an instance with fields of the declared types.
pub fn database_config(settings: &Value) -> DbResult<DatabaseConfig> {
    let Value::Model(model) = settings else {
        return Err(DbError::new(
            "TypeError",
            "not a DatabaseCommonSettings instance",
        ));
    };
    let field = |name: &str| model.get(name).cloned().unwrap_or(Value::None);
    let int = |name: &str| -> DbResult<Option<i64>> {
        match field(name) {
            Value::None => Ok(None),
            Value::Int(value) => value
                .as_i64()
                .map(Some)
                .ok_or_else(|| DbError::new("OverflowError", format!("{name} out of range"))),
            _ => Err(DbError::new("TypeError", format!("{name} is not an int"))),
        }
    };
    let provider = match field("provider") {
        Value::None => None,
        Value::Str(text) => Some(text),
        _ => return Err(DbError::new("TypeError", "provider is not a str")),
    };
    let required = |name: &str| {
        int(name)?.ok_or_else(|| DbError::new("TypeError", format!("{name} is not an int")))
    };
    Ok(DatabaseConfig {
        provider,
        compression_level: required("compression_level")?,
        initial_load_window_h: int("initial_load_window_h")?,
        keep_duration_h: int("keep_duration_h")?,
        autosave_interval_sec: int("autosave_interval_sec")?,
        compaction_interval_sec: int("compaction_interval_sec")?,
        batch_size: required("batch_size")?,
    })
}
