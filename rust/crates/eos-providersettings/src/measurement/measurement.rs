//! `akkudoktoreos/measurement/measurement.py`: the measurement settings models.

use std::collections::BTreeSet;
use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, ModelValidatorFn, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, ModelInstance, Value, py_eq};
use eos_time::pystr;

use crate::base::{schema_extra, settings_base_model, str_list};
use crate::measurement::household::{py_getattr, py_iter, str_literal};
use crate::seams::RecordAttributes;

/// `measurement.py:MeasurementChannelSettings`.
#[must_use]
pub fn measurement_channel_settings() -> Arc<ModelClass> {
    settings_base_model(
        "MeasurementChannelSettings",
        "akkudoktoreos.measurement.measurement",
        "Meaning of a raw measurement channel; no conversion is performed on storage.",
    )
    .field(
        "quantity",
        str_literal(&[
            "power",
            "cumulative_energy",
            "interval_energy",
            "temperature",
            "presence",
        ]),
        Field::required(),
    )
    .field(
        "unit",
        str_literal(&["W", "kW", "Wh", "kWh", "degC", "1"]),
        Field::required(),
    )
    .field(
        "integration_method",
        Type::optional(str_literal(&["hold", "linear"])),
        Field::default(Value::None),
    )
    .field(
        "max_gap_seconds",
        Type::optional(Type::Int),
        Field::default(Value::None).strict(true).gt(0_i64),
    )
    .field(
        "interval_seconds",
        Type::optional(Type::Int),
        Field::default(Value::None).strict(true).gt(0_i64),
    )
    .field(
        "timestamp_reference",
        Type::optional(str_literal(&["start", "end"])),
        Field::default(Value::None),
    )
    .model_validator(
        "validate_semantics",
        ModelValidatorFn::After(Arc::new(|instance, _| {
            if let Value::Model(channel) = instance {
                validate_semantics(channel).map_err(FnError::Value)?;
            }
            Ok(instance.clone())
        })),
    )
    .build()
}

/// The str field `name` of `model`, `""` for `None`.
fn text<'a>(model: &'a ModelInstance, name: &str) -> &'a str {
    match model.get(name) {
        Some(Value::Str(text)) => text,
        _ => "",
    }
}

/// Whether the field `name` of `model` is not `None`.
fn is_set(model: &ModelInstance, name: &str) -> bool {
    !matches!(model.get(name), None | Some(Value::None))
}

/// `validate_semantics`: the units and time semantics each quantity allows, in the order
/// of the reference's checks.
fn validate_semantics(channel: &ModelInstance) -> Result<(), String> {
    let quantity = text(channel, "quantity");
    let unit = text(channel, "unit");
    if matches!(quantity, "temperature" | "presence") {
        let expected_unit = if quantity == "temperature" {
            "degC"
        } else {
            "1"
        };
        if unit != expected_unit {
            return Err(format!("{quantity} channels require unit {expected_unit}."));
        }
        let integration = [
            "integration_method",
            "max_gap_seconds",
            "interval_seconds",
            "timestamp_reference",
        ];
        if integration.iter().any(|name| is_set(channel, name)) {
            return Err(
                "Temperature and presence channels do not define energy integration.".into(),
            );
        }
        return Ok(());
    }
    if quantity == "power" {
        if !matches!(unit, "W" | "kW") {
            return Err("Power channels require W or kW.".into());
        }
        if !is_set(channel, "integration_method") || !is_set(channel, "max_gap_seconds") {
            return Err("Power channels require integration_method and max_gap_seconds.".into());
        }
    } else {
        if !matches!(unit, "Wh" | "kWh") {
            return Err("Energy channels require Wh or kWh.".into());
        }
        if is_set(channel, "integration_method") {
            return Err("integration_method is only applicable to power channels.".into());
        }
    }
    if quantity == "interval_energy" {
        if !is_set(channel, "interval_seconds") || !is_set(channel, "timestamp_reference") {
            return Err(
                "Interval energy requires interval_seconds and timestamp_reference.".into(),
            );
        }
        if is_set(channel, "max_gap_seconds") {
            return Err("Interval energy uses explicit intervals, not max_gap_seconds.".into());
        }
    } else if is_set(channel, "interval_seconds") || is_set(channel, "timestamp_reference") {
        return Err("Interval metadata is only applicable to interval_energy channels.".into());
    }
    Ok(())
}

/// The `*_emr_keys` fields, each `Optional[list[str]]` with its description and example.
const METER_KEYS: [(&str, &str, &str); 4] = [
    (
        "load_emr_keys",
        "The keys of the measurements that are energy meter readings of a load [kWh].",
        "load0_emr",
    ),
    (
        "grid_export_emr_keys",
        "The keys of the measurements that are energy meter readings of energy export to \
         grid [kWh].",
        "grid_export_emr",
    ),
    (
        "grid_import_emr_keys",
        "The keys of the measurements that are energy meter readings of energy import from \
         grid [kWh].",
        "grid_import_emr",
    ),
    (
        "pv_production_emr_keys",
        "The keys of the measurements that are PV production energy meter readings [kWh].",
        "pv1_emr",
    ),
];

/// `measurement.py:MeasurementCommonSettings`.
#[must_use]
pub fn measurement_common_settings(
    channel: &Arc<ModelClass>,
    household: &Arc<ModelClass>,
    record_attributes: &Arc<dyn RecordAttributes>,
) -> Arc<ModelClass> {
    let mut builder = settings_base_model(
        "MeasurementCommonSettings",
        "akkudoktoreos.measurement.measurement",
        "Measurement Configuration.",
    )
    .field(
        "historic_hours",
        Type::optional(Type::Int),
        Field::default(Value::from(17520_i64))
            .ge(0_i64)
            .json_schema_extra(schema_extra(
                "Number of hours into the past for measurement data",
                Some(vec![Value::from(17520_i64)]),
            )),
    )
    .field(
        "channels",
        Type::dict(Type::Str, Type::Model(Arc::clone(channel))),
        Field::factory("dict", || Value::Dict(Dict::new())).json_schema_extra(schema_extra(
            "Typed raw measurement channels keyed by measurement key.",
            None,
        )),
    )
    .field(
        "household",
        Type::optional(Type::Model(Arc::clone(household))),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "Optional household energy balance definition.",
            Some(vec![Value::None]),
        )),
    )
    .field(
        "energy_context_seconds",
        Type::Int,
        Field::default(Value::from(86400_i64))
            .strict(true)
            .gt(0_i64)
            .le(604_800_i64),
    );
    for (name, description, example) in METER_KEYS {
        builder = builder.field(
            name,
            Type::optional(Type::list(Type::Str)),
            Field::default(Value::None)
                .json_schema_extra(schema_extra(description, Some(vec![str_list(&[example])]))),
        );
    }
    let record_attributes = Arc::clone(record_attributes);
    builder
        .field(
            "emr_max_gap_seconds",
            Type::optional(Type::Int),
            Field::default(Value::from(10800_i64))
                .strict(true)
                .gt(0_i64)
                .json_schema_extra(schema_extra(
                    "Longest gap between two readings of a `*_emr_keys` meter [s] whose \
                     energy is spread evenly over the gap. A longer gap has no energy value \
                     (unknown) instead. A meter with its own `channels` entry uses that \
                     entry's `max_gap_seconds`. None spreads every gap evenly.",
                    Some(vec![Value::from(10800_i64), Value::None]),
                )),
        )
        .model_validator(
            "validate_channels",
            ModelValidatorFn::After(Arc::new(move |instance, _| {
                if let Value::Model(settings) = instance {
                    validate_channels(settings, record_attributes.as_ref())?;
                }
                Ok(instance.clone())
            })),
        )
        .computed_field(
            "keys",
            Type::list(Type::Str),
            Some("The keys of the measurements that can be stored."),
            |settings| Value::List(keys(settings).into_iter().map(Value::Str).collect()),
        )
        .build()
}

/// The str items of the list field `name`, none for `None`.
fn str_items<'a>(settings: &'a ModelInstance, name: &str) -> Vec<&'a str> {
    match settings.get(name) {
        Some(Value::List(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::Str(item) => Some(item.as_str()),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The channels as (key, channel) pairs.
fn channels(settings: &ModelInstance) -> Vec<(&str, &ModelInstance)> {
    match settings.get("channels") {
        Some(Value::Dict(channels)) => channels
            .iter()
            .filter_map(|(key, channel)| match (key, channel) {
                (Value::Str(key), Value::Model(channel)) => Some((key.as_str(), &**channel)),
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    }
}

/// The computed field `keys`: the channel keys and the items of every truthy `*_keys`
/// field, sorted without duplicates (`sorted(set(key_list))`, code point order).
fn keys(settings: &ModelInstance) -> Vec<String> {
    let mut keys: BTreeSet<&str> = channels(settings).into_iter().map(|(key, _)| key).collect();
    for (name, _, _) in METER_KEYS {
        keys.extend(str_items(settings, name));
    }
    keys.into_iter().map(str::to_owned).collect()
}

/// `validate_channels`: channel keys that are no record attribute, the kWh meter of a
/// legacy `*_emr_keys` key, and household inputs among the keys.
///
/// ```python
/// if (not key or key != key.strip() or key.startswith("_")
///         or hasattr(DataRecord, key) or key in DataRecord.model_fields
///         or key == "sample_quality"):
///     raise ValueError(f"Invalid or reserved measurement channel key: {key!r}")
/// ```
///
/// `str.strip()` also strips `\x1c` to `\x1f`; `hasattr` lets the exception of a class
/// property through (`config`).
fn validate_channels(
    settings: &ModelInstance,
    record_attributes: &dyn RecordAttributes,
) -> Result<(), FnError> {
    for (key, channel) in channels(settings) {
        let reserved = key.is_empty()
            || pystr::strip(key) != key
            || key.starts_with('_')
            || record_attributes
                .record_attribute(key)
                .map_err(FnError::Other)?
            || key == "sample_quality";
        if reserved {
            return Err(FnError::Value(format!(
                "Invalid or reserved measurement channel key: {}",
                Value::from(key).repr()
            )));
        }
        let legacy = METER_KEYS
            .iter()
            .any(|(name, _, _)| str_items(settings, name).contains(&key));
        if legacy
            && (text(channel, "quantity") != "cumulative_energy" || text(channel, "unit") != "kWh")
        {
            return Err(FnError::Value(format!(
                "Legacy meter key {} must remain cumulative_energy in kWh.",
                Value::from(key).repr()
            )));
        }
    }
    // ```python
    // if self.household is not None:
    //     for item in self.household.inputs:
    //         if item.key not in self.keys:
    //             raise ValueError(f"Unknown household measurement key: {item.key!r}")
    // ```
    // With the values as they are: a household instance changed by assignment can hold
    // inputs that are no models and keys of any type.
    let household = settings.getattr("household").map_err(FnError::Other)?;
    if !matches!(household, Value::None) {
        let keys: Vec<Value> = keys(settings).into_iter().map(Value::Str).collect();
        for item in py_iter(py_getattr(household, "inputs")?)? {
            let key = py_getattr(&item, "key")?;
            if !keys.iter().any(|known| py_eq(known, key)) {
                // The `ValueError` of `repr` past 4300 digits is raised in the validator,
                // so it becomes a `value_error` of its own; other exceptions propagate.
                let shown = key.try_repr().map_err(|failure| {
                    if failure.class == "ValueError" {
                        FnError::Value(failure.message)
                    } else {
                        FnError::Other(failure)
                    }
                })?;
                return Err(FnError::Value(format!(
                    "Unknown household measurement key: {shown}"
                )));
            }
        }
    }
    Ok(())
}
