//! Typed projections of the validated settings in `prediction/pvforecast.py` and
//! `prediction/pvforecastakkudoktorlocal.py`. Defaults come from eos-providersettings.

use eos_data::{DataError, Result};
use eos_providersettings::prediction::{
    pvforecast::pv_forecast_plane_setting,
    pvforecastakkudoktorlocal::pv_forecast_akkudoktor_local_common_settings,
};
use eos_pvlib::{
    irradiance::SkyDiffuseModel,
    prediction::{pvforecastakkudoktorlocal as local, pvforecastpvlib as pv},
};
use eos_pydantic::{
    model::model_validate,
    value::{Dict, ModelInstance, Value},
};

/// Local forecast settings with validated interval, bounds and model.
#[derive(Clone, Debug)]
pub struct Settings {
    pub(crate) model: local::Settings,
    pub(crate) minutes: i64,
    pub(crate) forecast: Option<i64>,
    pub(crate) past: Option<i64>,
    pub(crate) models: String,
    pub(crate) shift: bool,
    pub(crate) calibrate: bool,
    pub(crate) days: i64,
    pub(crate) reference: i64,
    pub(crate) filter: bool,
    pub(crate) outage: f64,
    pub(crate) healthy: usize,
    pub(crate) width: i64,
    pub(crate) prior: f64,
    pub(crate) min: f64,
    pub(crate) max: f64,
    pub(crate) snow: bool,
    pub(crate) lookback: i64,
    pub(crate) snowfall: f64,
    pub(crate) depth: f64,
    pub(crate) feedback: bool,
    pub(crate) gain: f64,
    pub(crate) fraction: f64,
    pub(crate) memory: f64,
    pub(crate) detection: f64,
}

pub(crate) fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Float(x) => Some(*x),
        Value::Int(n) => Some(n.to_f64_saturating()),
        _ => None,
    }
}
fn integer(value: &Value) -> Option<i64> {
    if let Value::Int(n) = value {
        n.as_i64()
    } else {
        None
    }
}
fn invalid() -> DataError {
    DataError::value("Invalid PV forecast setting")
}

// A settings registry builds its own ModelClass instances. Revalidate their
// fields with this crate's class instead of relying on Arc identity.
fn validated(
    class: &std::sync::Arc<eos_pydantic::schema::ModelClass>,
    input: &Value,
) -> Result<Box<ModelInstance>> {
    let fields;
    let data = match input {
        Value::Model(model) if model.class.name == class.name => {
            fields = Value::Dict(Dict::from_str_pairs(model.dict.clone()));
            &fields
        }
        other => other,
    };
    match model_validate(class, data, None).map_err(DataError::from_model)? {
        Value::Model(model) => Ok(model),
        _ => Err(invalid()),
    }
}

impl Settings {
    /// Validate a settings dict (or a validated model). None uses the provider defaults.
    pub fn new(input: &Value) -> Result<Self> {
        let empty = Value::Dict(Dict::new());
        let data = if matches!(input, Value::None) {
            &empty
        } else {
            input
        };
        let m = validated(&pv_forecast_akkudoktor_local_common_settings(), data)?;
        let int = |key: &str| m.get(key).and_then(integer).ok_or_else(invalid);
        let float = |key: &str| m.get(key).and_then(number).ok_or_else(invalid);
        let flag = |key: &str| matches!(m.get(key), Some(Value::Bool(true)));
        let Some(Value::List(names)) = m.get("weather_models") else {
            return Err(invalid());
        };
        if names.len() > 256
            || names
                .iter()
                .any(|name| name.as_str_like().is_none_or(|s| s.len() > 256))
        {
            return Err(DataError::value(
                "Too many or oversized weather model names",
            ));
        }
        let models = names
            .iter()
            .filter_map(Value::as_str_like)
            .collect::<Vec<_>>()
            .join(",");
        let sky = m
            .get("transposition_model")
            .and_then(Value::as_str_like)
            .ok_or_else(invalid)?;
        Ok(Self {
            model: local::Settings {
                albedo: float("albedo")?,
                transposition_model: SkyDiffuseModel::from_name(sky).map_err(|_| invalid())?,
                apply_iam: flag("apply_iam"),
                temperature_coefficient: float("temperature_coefficient")?,
                inverter_efficiency: float("inverter_efficiency")?,
            },
            minutes: int("resolution_minutes")?,
            forecast: m.get("forecast_days").and_then(integer),
            past: m.get("past_days").and_then(integer),
            models,
            shift: flag("shift_to_interval_start"),
            calibrate: flag("calibration_enabled"),
            days: int("calibration_days")?,
            reference: int("calibration_reference_days")?,
            filter: flag("calibration_outage_filter_enabled"),
            outage: float("calibration_outage_threshold")?,
            healthy: int("calibration_min_healthy_days")? as usize,
            width: int("calibration_azimuth_bin_degrees")?,
            prior: float("calibration_prior_kwh")?,
            min: float("calibration_min_factor")?,
            max: float("calibration_max_factor")?,
            snow: flag("snow_enabled"),
            lookback: int("snow_lookback_days")?,
            snowfall: float("snow_threshold_snowfall_cm_per_hour")?,
            depth: float("snow_threshold_depth_cm")?,
            feedback: flag("snow_feedback_enabled"),
            gain: float("snow_feedback_gain")?,
            fraction: float("snow_feedback_min_fraction")?,
            memory: float("snow_feedback_memory_hours")?,
            detection: float("snow_detection_ratio")?,
        })
    }

    pub(crate) fn history(&self) -> i64 {
        if self.filter {
            self.days.max(self.reference)
        } else {
            self.days
        }
    }
    pub(crate) fn step(&self) -> i64 {
        self.minutes * crate::MINUTE
    }
    pub(crate) fn block(&self) -> &'static str {
        if self.minutes == 15 {
            "minutely_15"
        } else {
            "hourly"
        }
    }
}

/// Read the plane fields used by the local PVWatts chain.
pub fn local_plane(input: &Value) -> Result<local::Plane> {
    let m = validated(&pv_forecast_plane_setting(), input)?;
    let num = |key| m.get(key).and_then(number);
    let userhorizon = match m.get("userhorizon") {
        Some(Value::List(v)) if v.len() > 16_384 => {
            return Err(DataError::value("Horizon too large"));
        }
        Some(Value::List(v)) => Some(v.iter().filter_map(number).collect()),
        _ => None,
    };
    Ok(local::Plane {
        surface_tilt: num("surface_tilt"),
        surface_azimuth: num("surface_azimuth"),
        trackingtype: m.get("trackingtype").and_then(integer),
        peakpower: num("peakpower"),
        userhorizon,
        albedo: num("albedo"),
        mountingplace: m
            .get("mountingplace")
            .and_then(Value::as_str_like)
            .map(str::to_owned),
        loss: num("loss"),
        inverter_paco: num("inverter_paco"),
    })
}

/// Read the plane fields used by the CEC model chain.
pub fn pvlib_plane(input: &Value) -> Result<pv::Plane> {
    let m = validated(&pv_forecast_plane_setting(), input)?;
    let num = |key| m.get(key).and_then(number);
    let text = |key| m.get(key).and_then(Value::as_str_like).map(str::to_owned);
    let count = |key| match m.get(key) {
        None | Some(Value::None) => Ok(None),
        Some(v) => integer(v).map(Some).ok_or_else(invalid),
    };
    Ok(pv::Plane {
        surface_tilt: num("surface_tilt"),
        surface_azimuth: num("surface_azimuth"),
        module_model: text("module_model").map(pv::ModelSpec::Name),
        inverter_model: text("inverter_model").map(pv::ModelSpec::Name),
        modules_per_string: count("modules_per_string")?,
        strings_per_inverter: count("strings_per_inverter")?,
        mountingplace: text("mountingplace"),
        albedo: num("albedo"),
        loss: num("loss"),
        inverter_paco: num("inverter_paco"),
        userhorizon: !matches!(m.get("userhorizon"), None | Some(Value::None)),
        optimalangles: matches!(m.get("optimalangles"), Some(Value::Bool(true))),
        tracked: num("trackingtype").is_some_and(|kind| kind != 0.0),
    })
}
