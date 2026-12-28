//! `akkudoktoreos/prediction/pvforecastakkudoktorlocal.py`: the settings model, its
//! validators and `normalize_akkudoktor_settings`, which the PV forecast settings use.

use std::sync::Arc;

use eos_pydantic::schema::{
    Field, FieldValidatorFn, ModelBuilder, ModelClass, ModelValidatorFn, Type,
};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, Value, py_eq};

use crate::base::{schema_extra, settings_base_model};

/// `MAX_FORECAST_DAYS`: the bound of `forecast_days`.
pub const MAX_FORECAST_DAYS: i64 = 16;
/// `MAX_PAST_DAYS`: the bound of `past_days` and the day counts.
pub const MAX_PAST_DAYS: i64 = 92;
/// `TRANSPOSITION_MODELS`: the values of `transposition_model`.
pub const TRANSPOSITION_MODELS: [&str; 6] = [
    "isotropic",
    "klucher",
    "haydavies",
    "reindl",
    "king",
    "perez",
];

/// The type of `backend`: `Literal["remote", "local"]`.
#[must_use]
pub fn backend_type() -> Type {
    Type::Literal(vec![Value::from("remote"), Value::from("local")])
}

/// The fields of `PVForecastAkkudoktorLocalCommonSettings` in class order, the two that
/// `PVForecastAdaptiveAkkudoktorCommonSettings` redeclares given by the caller (a
/// redeclared field keeps its place).
#[must_use]
pub fn local_fields(
    builder: ModelBuilder,
    backend: Field,
    calibration_enabled: Field,
) -> ModelBuilder {
    builder
        .field(
            "backend",
            Type::Literal(vec![Value::from("remote"), Value::from("local")]),
            backend,
        )
        .field(
            "resolution_minutes",
            Type::Int,
            Field::default(Value::from(15_i64)).json_schema_extra(schema_extra(
                "Forecast resolution in minutes. 15 requests Open-Meteo's `minutely_15` \
            block (natively resolved over Central Europe and North America, \
            interpolated from hourly elsewhere); 60 requests the `hourly` block.",
                Some(vec![Value::from(15_i64), Value::from(60_i64)]),
            )),
        )
        .field(
            "forecast_days",
            Type::optional(Type::Int),
            Field::default(Value::None)
                .ge(1_i64)
                .le(MAX_FORECAST_DAYS)
                .json_schema_extra(schema_extra(
                    "Forecast horizon in days (1-16). Leave empty to derive it from \
            `prediction.hours`, which is what keeps the optimizer's tail horizon \
            fed.",
                    Some(vec![Value::None, Value::from(7_i64)]),
                )),
        )
        .field(
            "past_days",
            Type::optional(Type::Int),
            Field::default(Value::None)
                .ge(0_i64)
                .le(MAX_PAST_DAYS)
                .json_schema_extra(schema_extra(
                    "Days of past data to request (0-92). Leave empty to derive it from \
            `prediction.historic_hours`.",
                    Some(vec![Value::None, Value::from(3_i64)]),
                )),
        )
        .field(
            "weather_models",
            Type::list(Type::Str),
            Field::default(Value::List(vec![Value::from("best_match")]))
                .min_length(1)
                .json_schema_extra(schema_extra(
                    "Open-Meteo weather models to request. Listing more than one turns the \
            input into a poor-man's ensemble: the members are averaged per variable, \
            which is the cheapest reliable way to cut irradiance forecast error. \
            Costs no extra API calls.",
                    Some(vec![
                        Value::List(vec![Value::from("best_match")]),
                        Value::List(vec![
                            Value::from("icon_seamless"),
                            Value::from("ecmwf_ifs025"),
                            Value::from("gfs_seamless"),
                        ]),
                    ]),
                )),
        )
        .field(
            "transposition_model",
            Type::Str,
            Field::default(Value::from("perez")).json_schema_extra(schema_extra(
                "pvlib sky-diffuse transposition model: isotropic, klucher, haydavies, \
            reindl, king or perez.",
                Some(vec![Value::from("perez"), Value::from("haydavies")]),
            )),
        )
        .field(
            "albedo",
            Type::Float,
            Field::default(Value::Float(0.25))
                .ge(0.0)
                .le(1.0)
                .json_schema_extra(schema_extra(
                    "Ground albedo used for planes that do not set their own.",
                    Some(vec![Value::Float(0.25), Value::Float(0.2)]),
                )),
        )
        .field(
            "inverter_efficiency",
            Type::Float,
            Field::default(Value::Float(0.96))
                .gt(0.0)
                .le(1.0)
                .json_schema_extra(schema_extra(
                    "Nominal inverter efficiency (PVWatts eta_inv_nom).",
                    Some(vec![Value::Float(0.96), Value::Float(0.94)]),
                )),
        )
        .field(
            "temperature_coefficient",
            Type::Float,
            Field::default(Value::Float(-0.36)).json_schema_extra(schema_extra(
                "Module power temperature coefficient in %/degC (negative). Matches the \
            `cellCoEff` the akkudoktor.net forecast uses.",
                Some(vec![Value::Float(-0.36), Value::Float(-0.29)]),
            )),
        )
        .field(
            "apply_iam",
            Type::Bool,
            Field::default(Value::Bool(true)).json_schema_extra(schema_extra(
                "Apply the ASHRAE incidence-angle modifier to the beam component.",
                Some(vec![Value::Bool(true)]),
            )),
        )
        .field(
            "shift_to_interval_start",
            Type::Bool,
            Field::default(Value::Bool(true)).json_schema_extra(schema_extra(
                "Open-Meteo stamps an interval mean with the interval END. EOS labels an \
            interval by its START, so records are shifted back by one interval. \
            Disable only to compare like-for-like against a provider that does not.",
                Some(vec![Value::Bool(true)]),
            )),
        )
        .field("calibration_enabled", Type::Bool, calibration_enabled)
        .field(
            "calibration_days",
            Type::Int,
            Field::default(Value::from(30_i64))
                .ge(1_i64)
                .le(MAX_PAST_DAYS)
                .json_schema_extra(schema_extra(
                    "Length of the measurement window used to fit the correction.",
                    Some(vec![Value::from(30_i64), Value::from(14_i64)]),
                )),
        )
        .field(
            "calibration_reference_days",
            Type::Int,
            Field::default(Value::from(30_i64))
                .ge(3_i64)
                .le(MAX_PAST_DAYS)
                .json_schema_extra(schema_extra(
                    "Lookback used to distinguish healthy production from outages or \
            curtailment. If the calibration window contains too few healthy days, \
            the most recent healthy days from this reference window are used.",
                    Some(vec![Value::from(30_i64), Value::from(14_i64)]),
                )),
        )
        .field(
            "calibration_outage_filter_enabled",
            Type::Bool,
            Field::default(Value::Bool(true)).json_schema_extra(schema_extra(
                "Exclude days whose measured production is far below the recent healthy \
            plant level. This prevents inverter, battery and curtailment events from \
            being learned as permanent PV model losses.",
                Some(vec![Value::Bool(true)]),
            )),
        )
        .field(
            "calibration_outage_threshold",
            Type::Float,
            Field::default(Value::Float(0.55))
                .gt(0.0)
                .lt(1.0)
                .json_schema_extra(schema_extra(
                    "A day is treated as unavailable when its measured/modelled energy ratio \
            is below this fraction of the robust healthy reference ratio.",
                    Some(vec![Value::Float(0.55), Value::Float(0.5)]),
                )),
        )
        .field(
            "calibration_min_healthy_days",
            Type::Int,
            Field::default(Value::from(3_i64))
                .ge(1_i64)
                .le(31_i64)
                .json_schema_extra(schema_extra(
                    "Minimum number of healthy days used for a fit. Older healthy days from \
            the reference window are added when the recent window contains fewer.",
                    Some(vec![Value::from(3_i64)]),
                )),
        )
        .field(
            "calibration_azimuth_bin_degrees",
            Type::Int,
            Field::default(Value::from(45_i64))
                .ge(0_i64)
                .le(180_i64)
                .json_schema_extra(schema_extra(
                    "Width of the solar-azimuth bins for the correction. 0 fits a single \
            global factor only.",
                    Some(vec![
                        Value::from(45_i64),
                        Value::from(30_i64),
                        Value::from(15_i64),
                        Value::from(0_i64),
                    ]),
                )),
        )
        .field(
            "calibration_prior_kwh",
            Type::Float,
            Field::default(Value::Float(5.0))
                .ge(0.0)
                .json_schema_extra(schema_extra(
                    "Shrinkage strength: a bin needs this much modelled energy before its own \
            factor outweighs the global one. Higher is more conservative.",
                    Some(vec![Value::Float(5.0), Value::Float(20.0)]),
                )),
        )
        .field(
            "calibration_min_factor",
            Type::Float,
            Field::default(Value::Float(0.5))
                .gt(0.0)
                .json_schema_extra(schema_extra(
                    "Lower clamp on any fitted correction factor.",
                    Some(vec![Value::Float(0.5)]),
                )),
        )
        .field(
            "calibration_max_factor",
            Type::Float,
            Field::default(Value::Float(1.5))
                .gt(0.0)
                .json_schema_extra(schema_extra(
                    "Upper clamp on any fitted correction factor.",
                    Some(vec![Value::Float(1.5)]),
                )),
        )
        .field(
            "snow_enabled",
            Type::Bool,
            Field::default(Value::Bool(false)).json_schema_extra(schema_extra(
                "Model snow lying on the modules. Requests snowfall and snow depth from \
            Open-Meteo and runs the NREL snow coverage model (pvlib.snow) per plane, \
            which covers the modules on heavy snowfall and lets the snow slide off \
            with warmth and sunshine. Without this, the forecast after a snowfall \
            assumes clean modules.",
                Some(vec![Value::Bool(false), Value::Bool(true)]),
            )),
        )
        .field(
            "snow_lookback_days",
            Type::Int,
            Field::default(Value::from(7_i64))
                .ge(1_i64)
                .le(MAX_PAST_DAYS)
                .json_schema_extra(schema_extra(
                    "Days of past weather (and PV measurements) replayed on every update to \
            rebuild the current snow coverage. No state is stored between runs, so \
            this must reach back before the last relevant snowfall.",
                    Some(vec![Value::from(7_i64), Value::from(14_i64)]),
                )),
        )
        .field(
            "snow_threshold_snowfall_cm_per_hour",
            Type::Float,
            Field::default(Value::Float(0.5))
                .gt(0.0)
                .json_schema_extra(schema_extra(
                    "Snowfall rate that fully covers the modules (pvlib \
            `threshold_snowfall`). pvlib's default of 1.0 cm/h was tuned on US \
            station data; Open-Meteo's hourly model snowfall is smoother, so a lower \
            rate fits better.",
                    Some(vec![Value::Float(0.5), Value::Float(1.0)]),
                )),
        )
        .field(
            "snow_threshold_depth_cm",
            Type::Float,
            Field::default(Value::Float(1.0))
                .ge(0.0)
                .json_schema_extra(schema_extra(
                    "Ground snow depth below which the modules are assumed clear (pvlib \
            `threshold_depth`).",
                    Some(vec![Value::Float(1.0)]),
                )),
        )
        .field(
            "snow_feedback_enabled",
            Type::Bool,
            Field::default(Value::Bool(true)).json_schema_extra(schema_extra(
                "Correct the modelled snow coverage with measured PV production from \
            `measurement.pv_production_emr_keys`. Production well above the snow \
            model clears the coverage at once; production far below the clear-module \
            model raises it, but only while snow is plausible (snow on the ground or \
            already modelled on the modules). Needs cumulative meter readings.",
                Some(vec![Value::Bool(true)]),
            )),
        )
        .field(
            "snow_feedback_gain",
            Type::Float,
            Field::default(Value::Float(0.8))
                .gt(0.0)
                .le(1.0)
                .json_schema_extra(schema_extra(
                    "How far one measured interval pulls the coverage towards the observed \
            value (1.0 = adopt the observation).",
                    Some(vec![Value::Float(0.8), Value::Float(1.0)]),
                )),
        )
        .field(
            "snow_feedback_min_fraction",
            Type::Float,
            Field::default(Value::Float(0.05))
                .gt(0.0)
                .lt(1.0)
                .json_schema_extra(schema_extra(
                    "A measured interval is only used when the clear-module model expects at \
            least this fraction of the installed AC capacity. Dawn, dusk and dark \
            overcast carry no usable evidence about snow.",
                    Some(vec![Value::Float(0.05), Value::Float(0.1)]),
                )),
        )
        .field(
            "snow_feedback_memory_hours",
            Type::Float,
            Field::default(Value::Float(12.0))
                .gt(0.0)
                .json_schema_extra(schema_extra(
                    "When measured production shows more snow than modelled, the snow is \
            assumed to slide off slower than the NREL model says. This damping fades \
            back to the model's rate with this time constant after the last \
            measurement. Snow that measurements confirmed is not cleared by a \
            modelled snow-free ground until the ground has been snow-free for twice \
            this time in a row.",
                    Some(vec![Value::Float(12.0), Value::Float(24.0)]),
                )),
        )
        .field(
            "snow_detection_ratio",
            Type::Float,
            Field::default(Value::Float(0.5))
                .gt(0.0)
                .lt(1.0)
                .json_schema_extra(schema_extra(
                    "Measured/clear-model production ratio below which an interval counts as \
            evidence of snow the weather model missed.",
                    Some(vec![Value::Float(0.5), Value::Float(0.3)]),
                )),
        )
}

/// The validators both classes declare, in the order of the class body:
/// `validate_resolution`, `validate_transposition_model` and the model validator
/// `validate_calibration_bounds`.
#[must_use]
pub fn local_validators(builder: ModelBuilder) -> ModelBuilder {
    builder
        .field_validator(
            &["resolution_minutes"],
            "validate_resolution",
            FieldValidatorFn::After(Arc::new(|value, _| validate_resolution(value))),
        )
        .field_validator(
            &["transposition_model"],
            "validate_transposition_model",
            FieldValidatorFn::After(Arc::new(|value, _| validate_transposition_model(value))),
        )
        .model_validator(
            "validate_calibration_bounds",
            ModelValidatorFn::After(Arc::new(|instance, _| {
                validate_calibration_bounds(instance)?;
                Ok(instance.clone())
            })),
        )
}

/// `pvforecastakkudoktorlocal.py:PVForecastAkkudoktorLocalCommonSettings`.
#[must_use]
pub fn pv_forecast_akkudoktor_local_common_settings() -> Arc<ModelClass> {
    let builder = settings_base_model(
        "PVForecastAkkudoktorLocalCommonSettings",
        "akkudoktoreos.prediction.pvforecastakkudoktorlocal",
        "Common settings for the local (pvlib) PV forecast provider.",
    );
    let builder = local_fields(
        builder,
        Field::default(Value::from("local")).json_schema_extra(schema_extra(
            "Akkudoktor forecast backend. `local` (default) computes the forecast inside \
            EOS from Open-Meteo weather with pvlib. `remote` uses the api.akkudoktor.net \
            forecast service, which is overloaded and rejects some orientations; it is \
            kept only for an explicit opt-in.",
            Some(vec![Value::from("local"), Value::from("remote")]),
        )),
        Field::default(Value::Bool(false)).json_schema_extra(schema_extra(
            "Correct systematic model error against measured PV production. Requires \
            `measurement.pv_production_emr_keys` to be configured and fed. Fits a \
            global scale factor plus per-solar-azimuth factors, which is what \
            catches near-field shading the horizon profile misses.",
            Some(vec![Value::Bool(true)]),
        )),
    );
    local_validators(builder).build()
}

/// `validate_resolution`: `value not in (15, 60)` raises
/// `resolution_minutes must be 15 or 60, got {value}`.
fn validate_resolution(value: &Value) -> Result<Value, FnError> {
    if [15, 60]
        .iter()
        .any(|allowed| py_eq(value, &Value::from(*allowed)))
    {
        return Ok(value.clone());
    }
    Err(FnError::Value(format!(
        "resolution_minutes must be 15 or 60, got {}",
        py_str(value)?
    )))
}

/// `validate_transposition_model`: a value not in `TRANSPOSITION_MODELS` raises, the
/// tuple in its `repr`.
fn validate_transposition_model(value: &Value) -> Result<Value, FnError> {
    if TRANSPOSITION_MODELS
        .iter()
        .any(|model| py_eq(value, &Value::from(*model)))
    {
        return Ok(value.clone());
    }
    let models: Vec<String> = TRANSPOSITION_MODELS
        .iter()
        .map(|model| Value::from(*model).repr())
        .collect();
    Err(FnError::Value(format!(
        "Invalid transposition_model '{}', expected one of ({})",
        py_str(value)?,
        models.join(", ")
    )))
}

/// `validate_calibration_bounds`: `calibration_min_factor > calibration_max_factor`
/// raises.
pub fn validate_calibration_bounds(instance: &Value) -> Result<(), FnError> {
    let Value::Model(model) = instance else {
        return Ok(());
    };
    if let (Some(Value::Float(min)), Some(Value::Float(max))) = (
        model.get("calibration_min_factor"),
        model.get("calibration_max_factor"),
    ) && min > max
    {
        return Err(FnError::Value(
            "calibration_min_factor must not exceed calibration_max_factor".into(),
        ));
    }
    Ok(())
}

/// `format(value, "")` of a validated value in an f-string, which is `str(value)`.
///
/// # Errors
///
/// What `str()` raises: the `ValueError` of an int past 4300 digits, which the validator
/// raises in place of its own message (a `value_error` with that text), anything else
/// as it is.
fn py_str(value: &Value) -> Result<String, FnError> {
    value.try_str().map_err(|error| {
        if error.class == "ValueError" {
            FnError::Value(error.message)
        } else {
            FnError::Other(error)
        }
    })
}

/// `normalize_akkudoktor_settings(data)`: the before validator of the PV forecast
/// settings that moves the settings of the provider `PVForecastAkkudoktorLocal` of the
/// feature branch (`provider_settings.PVForecastAkkudoktorLocal`, `provider:
/// "PVForecastAkkudoktorLocal"`) to `akkudoktor`, without changing the caller's dict.
/// Current settings win over legacy entries; a value that is not a dict is returned
/// as it is.
///
/// # Errors
///
/// `ValueError` of legacy settings or of `akkudoktor` that are not a dict, when a
/// migration is due.
pub fn normalize_akkudoktor_settings(data: &Value) -> Result<Value, FnError> {
    let Value::Dict(data) = data else {
        return Ok(data.clone());
    };
    let key = |name: &str| Value::from(name);
    let providers = match data.get(&key("provider_settings")) {
        Some(Value::Dict(providers)) => Some(providers),
        _ => None,
    };
    // `providers.get(...)` is `None` for a missing key and for the value `None`.
    let legacy = providers
        .and_then(|providers| providers.get(&key("PVForecastAkkudoktorLocal")))
        .filter(|legacy| !matches!(legacy, Value::None));
    let selected_legacy = data
        .get(&key("provider"))
        .is_some_and(|provider| py_eq(provider, &key("PVForecastAkkudoktorLocal")));
    if legacy.is_none() && !selected_legacy {
        return Ok(Value::Dict(data.clone()));
    }
    let legacy = match legacy {
        None => None,
        Some(Value::Dict(legacy)) => Some(legacy),
        Some(_) => {
            return Err(FnError::Value(
                "PVForecastAkkudoktorLocal settings must be an object".into(),
            ));
        }
    };
    let empty = Dict::new();
    let current = match data.get(&key("akkudoktor")) {
        None => &empty,
        Some(Value::Dict(current)) => current,
        Some(_) => {
            return Err(FnError::Value(
                "pvforecast.akkudoktor settings must be an object".into(),
            ));
        }
    };
    let mut normalized = data.clone();
    let mut settings = legacy.cloned().unwrap_or_default();
    if selected_legacy {
        normalized.insert(key("provider"), key("PVForecastAkkudoktor"));
        settings.insert(key("backend"), key("local"));
    }
    for (name, value) in current.iter() {
        settings.insert(name.clone(), value.clone());
    }
    normalized.insert(key("akkudoktor"), Value::Dict(settings));
    if let Some(providers) = providers {
        let mut remaining = providers.clone();
        remaining.remove(&key("PVForecastAkkudoktorLocal"));
        if remaining.is_empty() {
            normalized.remove(&key("provider_settings"));
        } else {
            normalized.insert(key("provider_settings"), Value::Dict(remaining));
        }
    }
    Ok(Value::Dict(normalized))
}
