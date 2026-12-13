//! `akkudoktoreos/prediction/pvakkuadapt.py`: the settings model of the adaptive
//! Akkudoktor PV forecast.

use std::sync::Arc;

use eos_pydantic::model;
use eos_pydantic::schema::{Field, ModelClass, ModelValidatorFn, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{PyErrorValue, Value, py_eq};

use crate::base::settings_base_model;
use crate::prediction::pvforecastakkudoktorlocal::{local_fields, local_validators};

/// `pvakkuadapt.py:PVForecastAdaptiveAkkudoktorCommonSettings`, a subclass of
/// `PVForecastAkkudoktorLocalCommonSettings` (`local`): the fields of the base in their
/// places, `backend` and `calibration_enabled` redeclared with a bare default (without the
/// `json_schema_extra` of the base), its own fields after them, the validators of the base
/// and then `validate_adaptive`.
#[must_use]
pub fn pv_forecast_adaptive_akkudoktor_common_settings(local: &Arc<ModelClass>) -> Arc<ModelClass> {
    let builder = settings_base_model(
        "PVForecastAdaptiveAkkudoktorCommonSettings",
        "akkudoktoreos.prediction.pvakkuadapt",
        "Automatic defaults; configure measurements and reference flags on each plane.",
    )
    .subclass_of(local);
    let builder = local_fields(
        builder,
        Field::default(Value::from("local")),
        Field::default(Value::Bool(false)),
    )
    .field(
        "regional_weather_model",
        Type::optional(Type::Str),
        Field::default(Value::from("icon_d2")),
    )
    .field(
        "regional_horizon_hours",
        Type::Float,
        Field::default(Value::from(6_i64)).gt(0_i64).le(48_i64),
    )
    .field(
        "learning_days",
        Type::Int,
        Field::default(Value::from(21_i64)).ge(7_i64).le(30_i64),
    )
    .field(
        "min_training_days",
        Type::Int,
        Field::default(Value::from(5_i64)).ge(2_i64).le(14_i64),
    )
    .field(
        "max_ac_power_w",
        Type::Float,
        Field::default(Value::from(0_i64)).ge(0_i64),
    )
    .field(
        "nominal_total_peakpower_kw",
        Type::optional(Type::Float),
        Field::default(Value::None)
            .gt(0_i64)
            .description(
                "Known installed nameplate total; fitted plane powers may be effective \
                estimates.",
            )
            .examples(vec![Value::None]),
    )
    .field(
        "diagnostics_days",
        Type::Int,
        Field::default(Value::from(7_i64)).ge(1_i64).le(30_i64),
    )
    .field(
        "archive_retention_days",
        Type::Int,
        Field::default(Value::from(60_i64)).ge(31_i64).le(365_i64),
    )
    .field(
        "nowcast_enabled",
        Type::Bool,
        Field::default(Value::Bool(true)),
    )
    .field(
        "trend_enabled",
        Type::Bool,
        Field::default(Value::Bool(true)),
    )
    .field(
        "solar_response_enabled",
        Type::Bool,
        Field::default(Value::Bool(true)).description(
            "Learn empirical angular response relative to separate, eligible \
                reference arrays; activate only after issued-candidate validation.",
        ),
    )
    .field(
        "weather_response_enabled",
        Type::Bool,
        Field::default(Value::Bool(true)).description(
            "Archive received model weather and learn horizon/regime corrections; \
                activate only after issued-candidate validation.",
        ),
    )
    .field(
        "correction_mode",
        Type::Literal(vec![
            Value::from("auto"),
            Value::from("calibrated"),
            Value::from("local"),
            Value::from("trend"),
        ]),
        Field::default(Value::from("auto")).description(
            "Choose validated short-term candidates per group/lead, or explicitly fix \
                a correction stage.",
        ),
    )
    .field(
        "validation_days",
        Type::Int,
        Field::default(Value::from(7_i64)).ge(3_i64).le(30_i64),
    )
    .field(
        "min_validation_days",
        Type::Int,
        Field::default(Value::from(3_i64)).ge(2_i64).le(14_i64),
    )
    .field(
        "min_validation_samples",
        Type::Int,
        Field::default(Value::from(32_i64)).ge(8_i64),
    )
    .field(
        "min_validation_improvement",
        Type::Float,
        Field::default(Value::Float(0.02)).ge(0_i64).le(0.5),
    )
    .field(
        "training_delay_minutes",
        Type::Int,
        Field::default(Value::from(15_i64)).ge(0_i64).le(120_i64),
    )
    .field(
        "total_measurement_key",
        Type::optional(Type::Str),
        Field::default(Value::None)
            .min_length(1)
            .max_length(128)
            .description(
                "Optional whole-plant power channel when individual plane measurements \
                are unavailable.",
            )
            .examples(vec![Value::None]),
    )
    .field(
        "total_curtailment_sensitive",
        Type::Bool,
        Field::default(Value::Bool(false)),
    )
    .field(
        "total_curtailment_key",
        Type::optional(Type::Str),
        Field::default(Value::None)
            .min_length(1)
            .max_length(128)
            .examples(vec![Value::None]),
    )
    .field(
        "total_learning_guard_key",
        Type::optional(Type::Str),
        Field::default(Value::None)
            .min_length(1)
            .max_length(128)
            .examples(vec![Value::None]),
    )
    .field(
        "total_learning_guard_max",
        Type::optional(Type::Float),
        Field::default(Value::None)
            .allow_inf_nan(false)
            .examples(vec![Value::None]),
    )
    .field(
        "total_learning_guard_max_gap_seconds",
        Type::Int,
        Field::default(Value::from(600_i64)).ge(1_i64).le(3600_i64),
    );
    local_validators(builder)
        .model_validator(
            "validate_adaptive",
            ModelValidatorFn::AfterInPlace(Arc::new(|instance, _| validate_adaptive(instance))),
        )
        .build()
}

/// Python truthiness of a validated value (`None`, `""`, `False`, `0` are false).
fn truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::None) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Str(text)) => !text.is_empty(),
        Some(Value::Int(int)) => !int.is_zero(),
        Some(Value::Float(float)) => *float != 0.0,
        Some(Value::List(items)) => !items.is_empty(),
        Some(_) => true,
    }
}

/// `a > b` of two validated ints; `false` for anything else.
fn int_greater(a: Option<&Value>, b: Option<&Value>) -> bool {
    match (a, b) {
        (Some(Value::Int(a)), Some(Value::Int(b))) => a.to_big() > b.to_big(),
        _ => false,
    }
}

/// `validate_adaptive`: checks the interval semantics and the guards, and adds the
/// regional weather model to `weather_models` by assignment
/// (`self.weather_models = [...]`, which with `validate_assignment` validates the list,
/// runs the model validators again and adds `weather_models` to the fields set, also of a
/// default instance), then `["icon_d2"]` gets `"icon_seamless"` appended in place.
fn validate_adaptive(instance: &mut Value) -> Result<(), FnError> {
    let Value::Model(adaptive) = &*instance else {
        return Ok(());
    };
    let get = |name: &str| adaptive.get(name);
    let is = |name: &str, value: Value| get(name).is_some_and(|v| py_eq(v, &value));
    if !is("backend", Value::from("local"))
        || !is("resolution_minutes", Value::from(15))
        || !truthy(get("shift_to_interval_start"))
    {
        return Err(FnError::Value(
            "Adaptive PV requires local weather and 15-minute interval-start timestamps.".into(),
        ));
    }
    if truthy(get("calibration_enabled")) {
        return Err(FnError::Value(
            "Use adaptive learning instead of legacy calibration.".into(),
        ));
    }
    if int_greater(get("min_training_days"), get("learning_days")) {
        return Err(FnError::Value(
            "Training days cannot exceed the learning window.".into(),
        ));
    }
    if int_greater(get("min_validation_days"), get("validation_days")) {
        return Err(FnError::Value(
            "Validation days cannot exceed the validation window.".into(),
        ));
    }
    let guard_max_set = !matches!(get("total_learning_guard_max"), None | Some(Value::None));
    if truthy(get("total_learning_guard_key")) != guard_max_set {
        return Err(FnError::Value(
            "A total learning guard requires both key and upper bound.".into(),
        ));
    }
    if truthy(get("total_curtailment_key")) && truthy(get("total_learning_guard_key")) {
        return Err(FnError::Value(
            "Use either a total curtailment flag or learning guard.".into(),
        ));
    }
    let regional = get("regional_weather_model")
        .cloned()
        .unwrap_or(Value::None);
    if !matches!(regional, Value::None) && !py_eq(&regional, &Value::from("icon_d2")) {
        return Err(FnError::Value(
            "Only ICON D2 is supported as regional preference.".into(),
        ));
    }
    let models = match get("weather_models") {
        Some(Value::List(models)) => models.clone(),
        _ => return Ok(()),
    };
    if truthy(Some(&regional)) && !models.iter().any(|m| py_eq(m, &regional)) {
        let mut grown = models;
        grown.push(regional);
        model::setattr(instance, "weather_models", Value::List(grown)).map_err(|error| {
            FnError::Other(PyErrorValue {
                class: "ValidationError".into(),
                message: error.to_string(),
            })
        })?;
    }
    let Value::Model(adaptive) = instance else {
        return Ok(());
    };
    if let Some(Value::List(models)) = adaptive.get("weather_models")
        && models.len() == 1
        && models
            .first()
            .is_some_and(|m| py_eq(m, &Value::from("icon_d2")))
    {
        let mut grown = models.clone();
        grown.push(Value::from("icon_seamless"));
        adaptive.set_dict("weather_models", Value::List(grown));
    }
    Ok(())
}
