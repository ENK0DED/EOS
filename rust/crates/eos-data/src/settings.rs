//! Inputs of measurement/measurement.py from the validated settings section.
use crate::{DataError, Result};
use eos_measurement::energy::{
    IntegrationMethod, MeasurementChannelSettings, Quantity, TimestampReference, Unit,
};
use eos_providersettings::measurement::{household, measurement};
use eos_providersettings::seams::RecordAttributes;
use eos_pydantic::schema::ModelClass;
use eos_pydantic::value::{Int, PyErrorValue, Value};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

/// Public DataRecord names tested by MeasurementCommonSettings.validate_channels.
/// The validator itself rejects all private names before invoking this seam.
pub struct DataRecordAttributes;
impl RecordAttributes for DataRecordAttributes {
    fn record_attribute(&self, key: &str) -> std::result::Result<bool, PyErrorValue> {
        if matches!(key, "config" | "ems" | "ems_start_datetime") {
            return Err(PyErrorValue {
                class: "RuntimeError".into(),
                message: if key == "config" {
                    "Config access before init."
                } else {
                    "EMS access before init."
                }
                .into(),
            });
        }
        Ok(matches!(
            key,
            "clear"
                | "configured_data"
                | "configured_data_keys"
                | "construct"
                | "copy"
                | "date_time"
                | "dict"
                | "field_deprecated"
                | "field_description"
                | "field_examples"
                | "from_dict"
                | "from_json"
                | "from_orm"
                | "get"
                | "get_nested_value"
                | "init_configured_field_like_data"
                | "items"
                | "json"
                | "key_from_description"
                | "keys"
                | "keys_from_descriptions"
                | "model_computed_fields"
                | "model_config"
                | "model_construct"
                | "model_copy"
                | "model_dump"
                | "model_dump_json"
                | "model_extra"
                | "model_fields"
                | "model_fields_set"
                | "model_json_schema"
                | "model_parametrized_name"
                | "model_post_init"
                | "model_rebuild"
                | "model_validate"
                | "model_validate_json"
                | "model_validate_strings"
                | "mro"
                | "parse_file"
                | "parse_obj"
                | "parse_raw"
                | "pop"
                | "popitem"
                | "record_keys"
                | "record_keys_writable"
                | "register"
                | "reset_to_defaults"
                | "schema"
                | "schema_json"
                | "set_nested_value"
                | "setdefault"
                | "to_dict"
                | "to_json"
                | "track_nested_value"
                | "transform_to_datetime"
                | "update"
                | "update_forward_refs"
                | "validate"
                | "values"
        ))
    }
}

/// MeasurementCommonSettings with the DataRecord attribute check.
pub fn measurement_settings() -> &'static Arc<ModelClass> {
    static MODEL: OnceLock<Arc<ModelClass>> = OnceLock::new();
    MODEL.get_or_init(|| {
        measurement::measurement_common_settings(
            &measurement::measurement_channel_settings(),
            &household::household_settings(&household::household_input()),
            &(Arc::new(DataRecordAttributes) as Arc<dyn RecordAttributes>),
        )
    })
}

pub(crate) fn field<'a>(value: &'a Value, name: &str) -> &'a Value {
    match value {
        Value::Model(m) => m.get(name),
        Value::Dict(d) => d.get_str(name),
        _ => None,
    }
    .unwrap_or(&Value::None)
}
pub(crate) fn text<'a>(v: &'a Value, k: &str) -> Result<&'a str> {
    field(v, k)
        .as_str_like()
        .ok_or_else(|| DataError::type_error(format!("Expected string field {k}")))
}
pub(crate) fn number(v: &Value, k: &str) -> Result<f64> {
    match field(v, k) {
        Value::Float(x) => Ok(*x),
        Value::Int(i) => Ok(i.to_f64_saturating()),
        _ => Err(DataError::type_error(format!("Expected numeric field {k}"))),
    }
}
fn integer(v: &Value, k: &str) -> Option<Int> {
    match field(v, k) {
        Value::Int(i) => Some(i.clone()),
        _ => None,
    }
}

/// MeasurementChannelSettings fields of a validated channel.
///
/// # Errors
/// Invalid quantity or unit.
pub fn channel_settings(v: &Value) -> Result<MeasurementChannelSettings> {
    Ok(MeasurementChannelSettings {
        quantity: match text(v, "quantity")? {
            "power" => Quantity::Power,
            "cumulative_energy" => Quantity::CumulativeEnergy,
            "interval_energy" => Quantity::IntervalEnergy,
            "temperature" => Quantity::Temperature,
            "presence" => Quantity::Presence,
            _ => return Err(DataError::value("Unknown quantity")),
        },
        unit: match text(v, "unit")? {
            "W" => Unit::W,
            "kW" => Unit::KW,
            "Wh" => Unit::Wh,
            "kWh" => Unit::KWh,
            "degC" => Unit::DegC,
            "1" => Unit::One,
            _ => return Err(DataError::value("Unknown unit")),
        },
        integration_method: match field(v, "integration_method").as_str_like() {
            Some("linear") => Some(IntegrationMethod::Linear),
            Some("hold") => Some(IntegrationMethod::Hold),
            _ => None,
        },
        timestamp_reference: match field(v, "timestamp_reference").as_str_like() {
            Some("start") => Some(TimestampReference::Start),
            Some("end") => Some(TimestampReference::End),
            _ => None,
        },
        max_gap_seconds: integer(v, "max_gap_seconds"),
        interval_seconds: integer(v, "interval_seconds"),
    })
}

#[derive(Debug)]
pub(crate) struct Settings {
    pub channels: BTreeMap<String, MeasurementChannelSettings>,
    pub load_keys: Vec<String>,
    pub household: Value,
    pub context: i64,
    pub historic_hours: Option<Int>,
}

impl Settings {
    pub fn from_instance(v: &Value) -> Result<Self> {
        let mut channels = BTreeMap::new();
        let Value::Dict(typed) = field(v, "channels") else {
            return Err(DataError::type_error("Expected MeasurementCommonSettings"));
        };
        for (key, value) in typed.iter() {
            if let Some(key) = key.as_str_like() {
                channels.insert(key.to_owned(), channel_settings(value)?);
            }
        }
        let mut load_keys = Vec::new();
        for name in [
            "load_emr_keys",
            "grid_export_emr_keys",
            "grid_import_emr_keys",
            "pv_production_emr_keys",
        ] {
            if let Value::List(keys) = field(v, name) {
                for key in keys.iter().filter_map(Value::as_str_like) {
                    if name == "load_emr_keys" {
                        load_keys.push(key.to_owned());
                    }
                    channels
                        .entry(key.to_owned())
                        .or_insert_with(|| MeasurementChannelSettings {
                            quantity: Quantity::CumulativeEnergy,
                            unit: Unit::KWh,
                            max_gap_seconds: integer(v, "emr_max_gap_seconds"),
                            integration_method: None,
                            interval_seconds: None,
                            timestamp_reference: None,
                        });
                }
            }
        }
        Ok(Self {
            channels,
            load_keys,
            household: field(v, "household").clone(),
            context: integer(v, "energy_context_seconds")
                .and_then(|i| i.as_i64())
                .ok_or_else(|| DataError::value("Invalid energy context"))?,
            historic_hours: integer(v, "historic_hours"),
        })
    }
}
