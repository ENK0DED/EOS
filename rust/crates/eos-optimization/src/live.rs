//! Live input bindings for `optimization/request/request.py:PlanningRequest.resolve`.

use crate::grid::GridSizes;
use crate::request::{PenaltyValue, RequestSettings, SearchEffort};
use crate::requestdevices::{Measurements, Reading};
use crate::{Error, Result};
use eos_config::config::ConfigEos;
use eos_data::measurement::Measurement;
use eos_devsettings::common::{field, float_of, instance, int_of};
use eos_devsettings::devicemeasurement::{DEVICE_MEASUREMENT_MAX_AGE, MeasurementSource};
use eos_pydantic::value::{ModelInstance, Value};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, to_duration};
use std::cell::RefCell;

/// A required settings section.
///
/// # Errors
/// The section is unavailable.
pub fn section<'a>(config: &'a ConfigEos, key: &str) -> Result<&'a ModelInstance> {
    config
        .section(key)
        .and_then(instance)
        .ok_or_else(|| Error::value(format!("Missing configuration section {key}.")))
}

/// A required integer from a validated settings model.
///
/// # Errors
/// Missing or too large to represent.
pub fn integer(model: &ModelInstance, key: &str) -> Result<i64> {
    int_of(field(model, key)).ok_or_else(|| Error::value(format!("Invalid {key}.")))
}

/// Optimization parameters and horizon sizes for one run.
pub struct Settings {
    /// Search, prices and limits.
    pub request: RequestSettings,
    /// Requested control and tail horizons.
    pub sizes: GridSizes,
    /// SoC and thermal measurement freshness limit in seconds.
    pub max_age_seconds: i64,
    /// Lease on a thermal plan.
    pub plan_ttl_seconds: i64,
}

impl Settings {
    /// Report a short forecast budget as in config.py. Actual coverage decides the run.
    pub fn validate_optimization_horizons(&self, log: &mut Vec<String>) {
        let control = self.sizes.horizon_hours;
        let tail = self.sizes.tail_horizon_hours;
        match self.sizes.prediction_hours {
            Some(hours) if hours >= control => {
                if hours < control.saturating_add(tail) {
                    log.push(format!(
                        "Prediction horizon {hours} h covers the {control} h control horizon but not the requested {tail} h tail. The tail is shortened to {} h; raise prediction.hours to use it fully.",
                        hours - control
                    ));
                }
            }
            hours => {
                let prediction = hours.map_or_else(|| "None".into(), |h| h.to_string());
                log.push(format!(
                    "Prediction horizon {prediction} h is shorter than the {control} h control horizon. Increase prediction.hours to cover the control horizon when using live forecasts."
                ));
            }
        }
    }

    /// Read planning settings after adapter acquisition.
    ///
    /// # Errors
    /// A blocked migration or invalid settings.
    pub fn from_config(config: &ConfigEos) -> Result<Self> {
        if let Some(reason) = config.planning_block() {
            return Err(Error::value(reason));
        }
        let opt = section(config, "optimization")?;
        // Keep representable values for the slot diagnostics, including
        // oversized requests. A missing or wider integer has no slot count.
        let hours = |group: &str, key: &str, minimum| {
            let value = field(section(config, group)?, key);
            int_of(value).filter(|n| *n >= minimum).ok_or_else(|| {
                Error::value(format!(
                    "{group}.{key}={} must be a whole number of hours of at least {minimum} that fits in 64 bits.",
                    value.str()
                ))
            })
        };
        let limits = instance(field(section(config, "devices")?, "grid_connection"))
            .ok_or_else(|| Error::value("Missing grid connection settings."))?;
        let search = instance(field(opt, "search"))
            .ok_or_else(|| Error::value("Missing search settings."))?;
        let effort = match field(search, "effort").as_str_like() {
            Some("LOW") => SearchEffort::Low,
            Some("HIGH") => SearchEffort::High,
            Some("NORMAL") => SearchEffort::Normal,
            _ => return Err(Error::value("Invalid search effort.")),
        };
        let Value::Dict(values) = field(opt, "penalties") else {
            return Err(Error::value("Invalid penalties."));
        };
        let penalties = values
            .iter()
            .map(|(k, v)| {
                (
                    k.str(),
                    match v {
                        Value::Int(i) => PenaltyValue::Int(i.clone()),
                        Value::Float(x) => PenaltyValue::Float(*x),
                        _ => PenaltyValue::Str(v.str()),
                    },
                )
            })
            .collect();
        let number = |m: &ModelInstance, k: &str| {
            float_of(field(m, k)).ok_or_else(|| Error::value(format!("Invalid {k}.")))
        };
        Ok(Self {
            request: RequestSettings {
                planning_block: None,
                terminal_value_mode: field(opt, "terminal_value_mode").str(),
                terminal_value_euro_per_kwh: number(opt, "terminal_value_euro_per_kwh")?,
                terminal_value_window_hours: integer(opt, "terminal_value_window_hours")?,
                penalties,
                effort,
                time_budget_seconds: float_of(field(search, "time_budget_seconds")),
                import_limit_w: float_of(field(limits, "import_limit_w")),
                export_limit_w: float_of(field(limits, "export_limit_w")),
                import_limit_penalty_eur_per_kwh: number(
                    limits,
                    "import_limit_penalty_eur_per_kwh",
                )?,
                direct_marketing_enabled: matches!(
                    field(section(config, "feedintariff")?, "direct_marketing_enabled"),
                    Value::Bool(true)
                ),
                feed_in_tariff_provider: !matches!(
                    field(section(config, "feedintariff")?, "provider"),
                    Value::None
                ),
            },
            sizes: GridSizes {
                interval_seconds: integer(opt, "interval_sec")?,
                horizon_hours: hours("optimization", "horizon_hours", 1)?,
                tail_horizon_hours: hours("optimization", "tail_horizon_hours", 0)?,
                prediction_hours: Some(hours("prediction", "hours", 1)?),
            },
            max_age_seconds: integer(opt, "measurement_max_age_seconds")?,
            plan_ttl_seconds: integer(section(config, "thermal")?, "plan_ttl_seconds")?,
        })
    }
}

/// One measurement store shared by prediction refresh, electrical and thermal resolution.
pub struct LiveMeasurements<'a> {
    /// Lazy database reads require mutable access.
    pub store: RefCell<&'a mut Measurement>,
    /// Unrounded EMS timestamp.
    pub observation: &'a DateTime,
}

impl MeasurementSource for LiveMeasurements<'_> {
    /// Answers with the value nearest to the observation within the maximum age, as before
    /// upstream `d461b80d`. `Measurement.latest_reading` of the reference (the latest valid
    /// reading at or before the observation) is ported with the measurement store, in
    /// `eos_data::measurement::Measurement::latest_reading`; where that exists, this body is
    /// `self.store.borrow_mut().latest_reading(key, self.observation, &age)`.
    fn latest_reading(&self, key: &str) -> std::result::Result<Option<f64>, String> {
        let Formatted::Value(age) =
            to_duration(&Input::Str(DEVICE_MEASUREMENT_MAX_AGE.into()), &Input::None)
                .map_err(|e| e.to_string())?
        else {
            return Err("Expected duration".into());
        };
        let value = self
            .store
            .borrow_mut()
            .sequence
            .key_to_value(key, self.observation, Some(&age))
            .map_err(|e| e.py_str())?;
        match value {
            Value::None => Ok(None),
            Value::Str(s) => eos_time::pystr::float(&s)
                .map(Some)
                .map_err(|e| e.to_string()),
            _ => Ok(float_of(&value)),
        }
    }
}

impl Measurements for LiveMeasurements<'_> {
    fn history(&self, key: &str, start: &DateTime, end: &DateTime) -> Result<Vec<Reading>> {
        let (dates, values) =
            self.store
                .borrow_mut()
                .sequence
                .key_to_lists(key, Some(start), Some(end), false)?;
        Ok(dates.into_iter().zip(values.iter().map(float_of)).collect())
    }
}
