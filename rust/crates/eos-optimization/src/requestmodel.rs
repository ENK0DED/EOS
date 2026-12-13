//! Runtime request models of `optimization/request/request.py`.
use crate::request::RuntimeForecasts;
use crate::requestdevices::Observations;
use crate::thermal::Blocks;
use crate::{Error, Result};
use eos_coremodel::pydantic::{pydantic_base_config, pydantic_base_model};
use eos_devsettings::common::{field, float_of, instance, model_after, value_error};
use eos_pydantic::schema::{Config, Extra, Field, Meta, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time::{datetime, objects::as_datetime};
use std::sync::{Arc, OnceLock};

fn model(name: &str) -> ModelBuilder {
    pydantic_base_model(name)
        .module("akkudoktoreos.optimization.request.request")
        .config(Config {
            extra: Extra::Forbid,
            ..pydantic_base_config()
        })
}
fn empty_map() -> Field {
    Field::factory("dict", || Value::Dict(Dict::new()))
}
fn empty_list() -> Field {
    Field::factory("list", || Value::List(vec![]))
}

/// `RuntimeForecasts`, with four optional lists of floats.
#[must_use]
pub fn runtime_forecasts() -> Arc<ModelClass> {
    let mut m = model("RuntimeForecasts");
    for key in [
        "pv_forecast_wh",
        "total_load",
        "electricity_price_per_wh",
        "feed_in_tariff_per_wh",
    ] {
        m = m.field(
            key,
            Type::optional(Type::list(Type::Float)),
            Field::default(Value::None),
        );
    }
    m.build()
}

/// `BlockedInterval`. The reference does not require the end to follow the start.
#[must_use]
pub fn blocked_interval() -> Arc<ModelClass> {
    model("BlockedInterval")
        .field("start", datetime(), Field::required())
        .field("end", datetime(), Field::required())
        .build()
}

// WAITING (eos-providersettings): the base's PresenceAbsence omits both dates.
fn absence() -> Arc<ModelClass> {
    model("PresenceAbsence")
        .field("start", datetime(), Field::required())
        .field(
            "end",
            Type::optional(datetime()),
            Field::default(Value::None),
        )
        .field(
            "zone_ids",
            Type::list(Type::Str),
            empty_list().max_length(16),
        )
        .field(
            "label",
            Type::optional(Type::Str),
            Field::default(Value::None).max_length(80),
        )
        .model_validator(
            "validate_period",
            model_after(|m| {
                if let (Some(a), Some(b)) =
                    (as_datetime(field(m, "start")), as_datetime(field(m, "end")))
                {
                    if a.tz.is_some() != b.tz.is_some() {
                        return Err(value_error(
                            "Absence start and end must both carry an offset or both not",
                        ));
                    }
                    let ordered = if a.tz.is_none() {
                        a.n < b.n
                    } else {
                        a.timestamp().map_err(|e| value_error(e.to_string()))?
                            < b.timestamp().map_err(|e| value_error(e.to_string()))?
                    };
                    if !ordered {
                        return Err(value_error("Absence end must be after its start"));
                    }
                }
                Ok(())
            }),
        )
        .build()
}

fn request(name: &str) -> ModelBuilder {
    let soc = Type::annotated(Type::Float, vec![Meta::Ge(0.into()), Meta::Le(100.into())]);
    model(name)
        .field("soc", Type::dict(Type::Str, soc), empty_map())
        .field(
            "forecasts",
            Type::Model(runtime_forecasts()),
            empty_map().validate_default(true),
        )
        .field(
            "vehicle_available",
            Type::dict(Type::Str, Type::list(Type::Bool)),
            empty_map(),
        )
        .field(
            "heat_source_blocks",
            Type::dict(Type::Str, Type::list(Type::Model(blocked_interval()))),
            empty_map(),
        )
        .field("absences", Type::list(Type::Model(absence())), empty_list())
}

/// `PlanningRequest` without changed devices.
#[must_use]
pub fn planning_request() -> &'static Arc<ModelClass> {
    static MODEL: OnceLock<Arc<ModelClass>> = OnceLock::new();
    MODEL.get_or_init(|| request("PlanningRequest").build())
}

/// `EnergyManagementRunRequest` for JSON validation, preserving structured errors.
#[must_use]
pub fn energy_management_run_request() -> &'static Arc<ModelClass> {
    static MODEL: OnceLock<Arc<ModelClass>> = OnceLock::new();
    MODEL.get_or_init(|| {
        request("EnergyManagementRunRequest")
            .field("changed_devices", Type::list(Type::Str), empty_list())
            .build()
    })
}

/// Runtime arguments extracted from a validated request.
#[derive(Default)]
pub struct RunInputs {
    /// SoC percentages and availability.
    pub observations: Observations,
    /// Forecast overrides.
    pub forecasts: RuntimeForecasts,
    /// Heat source exclusions.
    pub blocks: Blocks,
    /// Validated absence instances to pass to the presence provider.
    pub absences: Vec<Value>,
    /// Events for the search.
    pub changed_devices: Vec<String>,
}

impl RunInputs {
    /// Extract fields of either validated model without reading any singleton.
    ///
    /// # Errors
    /// The input is not a validated planning request.
    pub fn from_model(value: &Value) -> Result<Self> {
        let invalid = || Error::value("Expected validated planning request");
        let m = instance(value).ok_or_else(invalid)?;
        let mut result = Self::default();
        for key in ["soc", "vehicle_available", "heat_source_blocks"] {
            let Value::Dict(items) = field(m, key) else {
                return Err(invalid());
            };
            for (name, v) in items.iter() {
                let id = name.as_str_like().ok_or_else(invalid)?.to_owned();
                match (key, v) {
                    ("soc", _) => {
                        result
                            .observations
                            .soc
                            .insert(id, float_of(v).ok_or_else(invalid)?);
                    }
                    ("vehicle_available", Value::List(values)) => {
                        result.observations.vehicle_available.insert(
                            id,
                            values
                                .iter()
                                .map(|b| matches!(b, Value::Bool(true)))
                                .collect(),
                        );
                    }
                    ("heat_source_blocks", Value::List(rows)) => {
                        let mut periods = vec![];
                        for row in rows {
                            let item = instance(row).ok_or_else(invalid)?;
                            let dt =
                                |key| as_datetime(field(item, key)).cloned().ok_or_else(invalid);
                            periods.push((dt("start")?, dt("end")?));
                        }
                        result.blocks.insert(id, periods);
                    }
                    _ => return Err(invalid()),
                }
            }
        }
        let supplied = instance(field(m, "forecasts")).ok_or_else(invalid)?;
        let series = |key| match field(supplied, key) {
            Value::None => Ok(None),
            Value::List(items) => items
                .iter()
                .map(|v| float_of(v).ok_or_else(invalid))
                .collect::<Result<Vec<_>>>()
                .map(Some),
            _ => Err(invalid()),
        };
        result.forecasts = RuntimeForecasts {
            pv_forecast_wh: series("pv_forecast_wh")?,
            total_load: series("total_load")?,
            electricity_price_per_wh: series("electricity_price_per_wh")?,
            feed_in_tariff_per_wh: series("feed_in_tariff_per_wh")?,
        };
        if let Value::List(items) = field(m, "absences") {
            result.absences.clone_from(items);
        }
        if let Value::List(items) = field(m, "changed_devices") {
            result.changed_devices = items.iter().map(Value::str).collect();
        }
        Ok(result)
    }
}
