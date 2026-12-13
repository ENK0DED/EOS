//! Stand-ins for the section models of packages that are not on the base of this crate:
//! `CacheCommonSettings` (`core/cachesettings.py`, WAITING (eos-cache)),
//! `DatabaseCommonSettings` (`core/database.py`, WAITING (eos-database)) and
//! `ThermalCommonSettings` (`thermal/thermalsettings.py`, WAITING (thermal part 2)).
//!
//! Each is one argument of [`crate::classes::Sections`]: when the package lands, its class
//! takes the place of the stand-in there. The cache and database stand-ins are declared as
//! the reference declares them (fields, defaults, constraints, validators, computed
//! fields). The thermal stand-in holds the top-level fields with their default values and
//! `Any` as type: what a client or a file gives is taken as it is, not validated (the nested
//! models of the thermal settings are thermal part 2).

use std::sync::Arc;

use eos_pydantic::ext::{PathObject, PathType};
use eos_pydantic::schema::{Config, Field, FieldValidatorFn, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, Value};

use crate::base::{extra, settings_model};

/// `class CacheCommonSettings(SettingsBaseModel)`.
// WAITING (eos-cache): the class of `core/cachesettings.py`.
#[must_use]
pub fn cache_common_settings() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    Arc::clone(CLASS.get_or_init(|| {
        settings_model(
            "CacheCommonSettings",
            "akkudoktoreos.core.cachesettings",
            "Cache Configuration.",
        )
        .field(
            "subpath",
            Type::optional(PathType::annotation()),
            Field::default("cache")
                .validate_default(true)
                .json_schema_extra(extra("Sub-path for the EOS cache data directory.", None)),
        )
        .field(
            "cleanup_interval",
            Type::Float,
            Field::default(5.0 * 60.0).ge(5.0).json_schema_extra(extra(
                "Intervall in seconds for EOS file cache cleanup.",
                None,
            )),
        )
        .build()
    }))
}

/// `CacheCommonSettings.path()`: `/data/cache` in the Home Assistant add-on, else
/// `general.data_folder_path / subpath`, `None` without either.
#[must_use]
pub fn cache_path(
    home_assistant_addon: bool,
    data_folder_path: Option<&PathObject>,
    subpath: Option<&PathObject>,
) -> Option<PathObject> {
    if home_assistant_addon {
        return Some(PathObject::new("/data/cache", true));
    }
    let (base, sub) = (data_folder_path?, subpath?);
    if sub.text.starts_with('/') {
        return Some(sub.clone());
    }
    let joined = if base.text.ends_with('/') {
        format!("{}{}", base.text, sub.text)
    } else {
        format!("{}/{}", base.text, sub.text)
    };
    Some(PathObject::new(&joined, base.concrete))
}

/// `core/database.py:database_providers`.
pub const DATABASE_PROVIDERS: [&str; 3] = ["LMDB", "SQLite", "NoDB"];

/// `DatabaseCommonSettings.validate_provider` (after, `provider`).
fn validate_database_provider(value: &Value) -> Result<Value, FnError> {
    match value {
        Value::None => Ok(Value::None),
        Value::Str(text) if DATABASE_PROVIDERS.contains(&text.as_str()) => Ok(value.clone()),
        other => Err(FnError::Value(format!(
            "Provider '{}' is not a valid database provider: ['LMDB', 'SQLite', 'NoDB'].",
            other.str()
        ))),
    }
}

/// `class DatabaseCommonSettings(SettingsBaseModel)`.
// WAITING (eos-database): the class of `core/database.py`.
#[must_use]
pub fn database_common_settings() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    Arc::clone(CLASS.get_or_init(|| {
        let int_examples = |values: &[i64]| Some(values.iter().map(|v| Value::from(*v)).collect());
        settings_model(
            "DatabaseCommonSettings",
            "akkudoktoreos.core.database",
            "Configuration model for database settings.\n\nAttributes:\n    provider: Optional \
             provider identifier (e.g. \"LMDB\").\n    max_records_in_memory: Maximum records \
             kept in memory before auto-save.\n    auto_save: Whether to auto-save when \
             threshold exceeded.\n    batch_size: Batch size for batch operations.",
        )
        .config(Config {
            validate_assignment: true,
            ..eos_coremodel::pydantic::pydantic_base_config()
        })
        .field(
            "provider",
            Type::optional(Type::Str),
            Field::default(Value::None).json_schema_extra(extra(
                "Database provider id of provider to be used.",
                Some(vec![Value::from("LMDB")]),
            )),
        )
        .field(
            "compression_level",
            Type::Int,
            Field::default(9).ge(0).le(9).json_schema_extra(extra(
                "Compression level for database record data.",
                int_examples(&[0, 9]),
            )),
        )
        .field(
            "initial_load_window_h",
            Type::optional(Type::Int),
            Field::default(Value::None).ge(0).json_schema_extra(extra(
                "Specifies the default duration of the initial load window when loading \
                 records from the database, in hours. If set to None, the full available range \
                 is loaded. The window is centered around the current time by default, unless \
                 a different center time is specified. Different database namespaces may \
                 define their own default windows.",
                Some(vec![Value::from("48"), Value::from("None")]),
            )),
        )
        .field(
            "keep_duration_h",
            Type::optional(Type::Int),
            Field::default(Value::None).ge(0).json_schema_extra(extra(
                "Default maximum duration records shall be kept in database [hours, none].\n\
                 None indicates forever. Database namespaces may have diverging definitions.",
                Some(vec![Value::from(48), Value::from("none")]),
            )),
        )
        .field(
            "autosave_interval_sec",
            Type::optional(Type::Int),
            Field::default(10).ge(5).json_schema_extra(extra(
                "Automatic saving interval [seconds].\nSet to None to disable automatic saving.",
                int_examples(&[5]),
            )),
        )
        .field(
            "compaction_interval_sec",
            Type::optional(Type::Int),
            Field::default(3600).ge(0).json_schema_extra(extra(
                "Interval in between automatic tiered compaction runs [seconds].\nCompaction \
                 downsamples old records to reduce storage while retaining coverage. Set to \
                 None to disable automatic compaction.",
                int_examples(&[3600]),
            )),
        )
        .field(
            "batch_size",
            Type::Int,
            Field::default(100).json_schema_extra(extra(
                "Number of records to process in batch operations.",
                int_examples(&[100]),
            )),
        )
        .computed_field(
            "providers",
            Type::list(Type::Str),
            Some("Return available database provider ids."),
            |_| Value::List(DATABASE_PROVIDERS.iter().map(|p| Value::from(*p)).collect()),
        )
        .field_validator(
            &["provider"],
            "validate_provider",
            FieldValidatorFn::After(Arc::new(|value, _| validate_database_provider(value))),
        )
        .build()
    }))
}

/// `{key: value, ...}` of str keys.
fn dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    ))
}

/// The default of `ThermalCommonSettings.tracking` as its dump.
fn thermal_tracking_default() -> Value {
    dict(vec![
        ("enabled", Value::Bool(false)),
        ("operation", Value::from("pilot")),
        ("zone_id", Value::None),
        ("minimum_temperature_c", Value::Float(18.0)),
        ("occupied_tolerance_c", Value::Float(0.3)),
        ("max_increase_c", Value::Float(0.5)),
        ("maximum_preheat_temperature_c", Value::Float(30.0)),
        ("max_decrease_c", Value::Float(0.5)),
        ("cold_guard_below_manual_c", Value::Float(0.25)),
        ("measured_room_ceiling_above_manual_c", Value::Float(0.5)),
        ("lease_seconds", Value::from(150)),
        ("operator_max_age_seconds", Value::from(90)),
        ("room_max_age_seconds", Value::from(180)),
        ("presence_max_age_seconds", Value::from(90)),
        ("source_max_age_seconds", Value::from(1800)),
        ("absence_delay_seconds", Value::from(1800)),
    ])
}

/// `class ThermalCommonSettings(SettingsBaseModel)`: the stand-in described in the module.
// WAITING (thermal part 2): the class of `thermal/thermalsettings.py`.
#[must_use]
pub fn thermal_common_settings() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    Arc::clone(CLASS.get_or_init(|| {
        let mut builder = settings_model(
            "ThermalCommonSettings",
            "akkudoktoreos.thermal.thermalsettings",
            "Thermal planning settings (stand-in until thermal part 2).",
        )
        .field("mode", Type::Any, Field::default("off"))
        .field(
            "zones",
            Type::Any,
            Field::factory("dict", || Value::Dict(Dict::new())),
        )
        .field(
            "tracking",
            Type::Any,
            Field::factory("ThermalTrackingSettings", thermal_tracking_default),
        );
        let scalars: [(&str, Value); 9] = [
            ("planning_time_limit_seconds", Value::Float(60.0)),
            ("electric_power_block_seconds", Value::from(1800)),
            ("solver_process_memory_limit_mb", Value::from(1024)),
            ("solver_process_grace_seconds", Value::Float(5.0)),
            ("pattern_polish_seconds", Value::Float(0.0)),
            ("plan_ttl_seconds", Value::from(1800)),
            ("absence_delay_seconds", Value::from(1800)),
            ("measurement_max_age_seconds", Value::from(180)),
            ("presence_max_age_seconds", Value::from(90)),
        ];
        for (name, default) in scalars {
            builder = builder.field(name, Type::Any, Field::default(default));
        }
        builder.build()
    }))
}
