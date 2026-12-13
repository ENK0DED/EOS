//! `akkudoktoreos/prediction/pvforecast.py`: the plane settings and the PV forecast
//! settings.

use std::sync::Arc;

use eos_pydantic::schema::{
    Field, FieldValidatorFn, ModelBuilder, ModelClass, ModelValidatorFn, Type,
};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{ModelInstance, PyErrorValue, Value};

use crate::base::{
    factory_model, nested_field, providers_computed, schema_extra, settings_base_model, str_dict,
    validate_provider,
};
use crate::prediction::pvforecastakkudoktorlocal::normalize_akkudoktor_settings;
use crate::seams::{PredictionProviderIds, ProviderKind};

/// `pvforecast.py:PVForecastPlaneSetting`.
#[must_use]
pub fn pv_forecast_plane_setting() -> Arc<ModelClass> {
    settings_base_model(
        "PVForecastPlaneSetting",
        "akkudoktoreos.prediction.pvforecast",
        "PV Forecast Plane Configuration.",
    )
    .field(
        "name",
        Type::optional(Type::Str),
        Field::default(Value::None)
            .description("Readable PV string name.")
            .examples(vec![Value::None]),
    )
    .field(
        "measurement_key",
        Type::optional(Type::Str),
        Field::default(Value::None)
            .description("Matching EOS power measurement key for adaptive learning.")
            .examples(vec![Value::None]),
    )
    .field(
        "nowcast_reference",
        Type::Bool,
        Field::default(Value::Bool(false))
            .description("Use this independent array as a local weather reference."),
    )
    .field(
        "curtailment_sensitive",
        Type::Bool,
        Field::default(Value::Bool(false)).description(
            "Battery-full curtailment possible; exclude from unrestricted weather \
            learning.",
        ),
    )
    .field(
        "parameters_estimated",
        Type::Bool,
        Field::default(Value::Bool(false)).description(
            "Geometry and peak power are effective fitted model estimates, not \
            verified nameplate data.",
        ),
    )
    .field(
        "correction_group",
        Type::optional(Type::Str),
        Field::default(Value::None)
            .min_length(1)
            .max_length(128)
            .description(
                "Optional group of planes sharing short-term validation. Unset \
            independent references share one group; other planes are separate.",
            )
            .examples(vec![Value::None]),
    )
    .field(
        "curtailment_key",
        Type::optional(Type::Str),
        Field::default(Value::None)
            .min_length(1)
            .max_length(128)
            .description(
                "Optional measured flag: 0 explicitly unrestricted, 1 curtailed. Missing \
            or stale flags never authorize learning a curtailment-sensitive plane.",
            )
            .examples(vec![Value::None]),
    )
    .field(
        "learning_guard_key",
        Type::optional(Type::Str),
        Field::default(Value::None)
            .min_length(1)
            .max_length(128)
            .description(
                "Optional site-specific positive learning guard, e.g. battery SoC, as an \
            alternative to a binary curtailment flag.",
            )
            .examples(vec![Value::None]),
    )
    .field(
        "learning_guard_max",
        Type::optional(Type::Float),
        Field::default(Value::None)
            .allow_inf_nan(false)
            .description(
                "Learn only while every supported guard value is below this bound. This \
            is an explicit site assumption, not automatic curtailment detection.",
            )
            .examples(vec![Value::None]),
    )
    .field(
        "learning_guard_max_gap_seconds",
        Type::Int,
        Field::default(Value::from(600_i64)).ge(1_i64).le(3600_i64),
    )
    .field(
        "surface_tilt",
        Type::optional(Type::Float),
        Field::default(Value::Float(30.0))
            .ge(0.0)
            .le(90.0)
            .json_schema_extra(schema_extra(
                "Tilt angle from horizontal plane. Ignored for two-axis tracking.",
                Some(vec![Value::Float(10.0), Value::Float(20.0)]),
            )),
    )
    .field(
        "surface_azimuth",
        Type::optional(Type::Float),
        Field::default(Value::Float(180.0))
            .ge(0.0)
            .le(360.0)
            .json_schema_extra(schema_extra(
                "Orientation (azimuth angle) of the (fixed) plane. Clockwise from north \
            (north=0, east=90, south=180, west=270).",
                Some(vec![Value::Float(180.0), Value::Float(90.0)]),
            )),
    )
    .field(
        "userhorizon",
        Type::optional(Type::list(Type::Float)),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "Elevation of horizon in degrees, at equally spaced azimuth clockwise \
            from north.",
            Some(vec![
                Value::List(vec![
                    Value::Float(10.0),
                    Value::Float(20.0),
                    Value::Float(30.0),
                ]),
                Value::List(vec![
                    Value::Float(5.0),
                    Value::Float(15.0),
                    Value::Float(25.0),
                ]),
            ]),
        )),
    )
    .field(
        "peakpower",
        Type::optional(Type::Float),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "Nominal power of PV system in kW.",
            Some(vec![Value::Float(5.0), Value::Float(3.5)]),
        )),
    )
    .field(
        "pvtechchoice",
        Type::optional(Type::Str),
        Field::default(Value::from("crystSi")).json_schema_extra(schema_extra(
            "PV technology. One of 'crystSi', 'CIS', 'CdTe', 'Unknown'.",
            None,
        )),
    )
    .field(
        "mountingplace",
        Type::optional(Type::Str),
        Field::default(Value::from("building")).json_schema_extra(schema_extra(
            "Type of mounting for PV system. Options are 'free' for free-standing and \
            'building' for building-integrated.",
            None,
        )),
    )
    .field(
        "loss",
        Type::optional(Type::Float),
        Field::default(Value::Float(14.0))
            .json_schema_extra(schema_extra("Sum of PV system losses in percent", None)),
    )
    .field(
        "trackingtype",
        Type::optional(Type::Int),
        Field::default(Value::None)
            .ge(0_i64)
            .le(5_i64)
            .json_schema_extra(schema_extra(
                "Type of suntracking. 0=fixed, 1=single horizontal axis aligned \
            north-south, 2=two-axis tracking, 3=vertical axis tracking, 4=single \
            horizontal axis aligned east-west, 5=single inclined axis aligned \
            north-south.",
                Some(vec![
                    Value::from(0_i64),
                    Value::from(1_i64),
                    Value::from(2_i64),
                    Value::from(3_i64),
                    Value::from(4_i64),
                    Value::from(5_i64),
                ]),
            )),
    )
    .field(
        "optimal_surface_tilt",
        Type::optional(Type::Bool),
        Field::default(Value::Bool(false)).json_schema_extra(schema_extra(
            "Calculate the optimum tilt angle. Ignored for two-axis tracking.",
            Some(vec![Value::Bool(false)]),
        )),
    )
    .field(
        "optimalangles",
        Type::optional(Type::Bool),
        Field::default(Value::Bool(false)).json_schema_extra(schema_extra(
            "Calculate the optimum tilt and azimuth angles. Ignored for two-axis \
            tracking.",
            Some(vec![Value::Bool(false)]),
        )),
    )
    .field(
        "albedo",
        Type::optional(Type::Float),
        Field::default(Value::Float(0.2)).json_schema_extra(schema_extra(
            "Proportion of the light hitting the ground that it reflects back.",
            Some(vec![Value::None]),
        )),
    )
    .field(
        "module_model",
        Type::optional(Type::Str),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "Model of the PV modules of this plane.",
            Some(vec![Value::None]),
        )),
    )
    .field(
        "inverter_model",
        Type::optional(Type::Str),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "Model of the inverter of this plane.",
            Some(vec![Value::None]),
        )),
    )
    .field(
        "inverter_paco",
        Type::optional(Type::Int),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "AC power rating of the inverter [W].",
            Some(vec![Value::from(6000_i64), Value::from(4000_i64)]),
        )),
    )
    .field(
        "modules_per_string",
        Type::optional(Type::Int),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "Number of the PV modules of the strings of this plane.",
            Some(vec![Value::from(20_i64)]),
        )),
    )
    .field(
        "strings_per_inverter",
        Type::optional(Type::Int),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "Number of the strings of the inverter of this plane.",
            Some(vec![Value::from(2_i64)]),
        )),
    )
    .field_validator(
        &["mountingplace"],
        "validate_mountingplace",
        FieldValidatorFn::After(Arc::new(|value, _| {
            one_of(value, &["free", "building"], "mountingplace")
        })),
    )
    .field_validator(
        &["pvtechchoice"],
        "validate_pvtechchoice",
        FieldValidatorFn::After(Arc::new(|value, _| {
            one_of(
                value,
                &["crystSi", "CIS", "CdTe", "Unknown"],
                "pvtechchoice",
            )
        })),
    )
    .model_validator(
        "validate_list_length",
        ModelValidatorFn::After(Arc::new(|instance, _| {
            validate_list_length(instance)?;
            Ok(instance.clone())
        })),
    )
    .build()
}

/// Python truthiness of a validated optional str (`None` and `""` are false).
fn truthy_str(value: Option<&Value>) -> bool {
    matches!(value, Some(Value::Str(text)) if !text.is_empty())
}

/// `validate_mountingplace` and `validate_pvtechchoice`: a str not among `choices`
/// raises `Invalid {what}: {value}`; `None` passes.
fn one_of(value: &Value, choices: &[&str], what: &str) -> Result<Value, FnError> {
    match value {
        Value::Str(text) if !choices.contains(&text.as_str()) => {
            Err(FnError::Value(format!("Invalid {what}: {text}")))
        }
        _ => Ok(value.clone()),
    }
}

/// `validate_list_length` (it checks the learning keys and the orientation, not lengths).
fn validate_list_length(instance: &Value) -> Result<(), FnError> {
    let Value::Model(plane) = instance else {
        return Ok(());
    };
    let get = |name: &str| plane.get(name);
    let guard_max_set = !matches!(get("learning_guard_max"), None | Some(Value::None));
    if truthy_str(get("learning_guard_key")) != guard_max_set {
        return Err(FnError::Value(
            "A learning guard requires both a key and an explicit upper bound.".into(),
        ));
    }
    if truthy_str(get("curtailment_key")) && truthy_str(get("learning_guard_key")) {
        return Err(FnError::Value(
            "Use either a curtailment flag or a site-specific learning guard.".into(),
        ));
    }
    if let Some(Value::Str(key)) = get("measurement_key")
        && !key.is_empty()
        && ["curtailment_key", "learning_guard_key"]
            .iter()
            .any(|other| matches!(get(other), Some(Value::Str(text)) if text == key))
    {
        return Err(FnError::Value(
            "Power and learning-status measurements must use distinct keys.".into(),
        ));
    }
    let unset = |name: &str| matches!(get(name), None | Some(Value::None));
    let two_axis = matches!(get("trackingtype"), Some(Value::Int(int)) if int.as_i64() == Some(2));
    if two_axis {
        if unset("surface_azimuth") {
            return Err(FnError::Value(
                "If trackingtype is set, azimuth must be set as well.".into(),
            ));
        }
    } else if unset("surface_tilt") || unset("surface_azimuth") {
        return Err(FnError::Value(
            "surface_tilt and surface_azimuth must be set.".into(),
        ));
    }
    Ok(())
}

/// The classes of the nested settings of [`pv_forecast_common_settings`].
pub struct Nested<'a> {
    /// `PVForecastAkkudoktorLocalCommonSettings`.
    pub akkudoktor: &'a Arc<ModelClass>,
    /// `PVForecastAdaptiveAkkudoktorCommonSettings`.
    pub adaptive: &'a Arc<ModelClass>,
    /// `PVForecastImportCommonSettings`.
    pub pvforecastimport: &'a Arc<ModelClass>,
    /// `PVForecastVrmCommonSettings`.
    pub vrm: &'a Arc<ModelClass>,
    /// `PVForecastHomeAssistantCommonSettings`.
    pub homeassistant: &'a Arc<ModelClass>,
    /// `PVForecastPVLibCommonSettings`.
    pub pvlib: &'a Arc<ModelClass>,
    /// `PVForecastPVNodeCommonSettings`.
    pub pvnode: &'a Arc<ModelClass>,
    /// `PVForecastForecastSolarCommonSettings`.
    pub forecastsolar: &'a Arc<ModelClass>,
    /// `PVForecastSolcastCommonSettings`.
    pub solcast: &'a Arc<ModelClass>,
    /// `PVForecastPlaneSetting`.
    pub plane: &'a Arc<ModelClass>,
}

/// `pvforecast.py:PVForecastCommonSettings`, with `pvforecast_provider_ids()`
/// (`prediction_provider_ids(PVForecastProvider)`) from `provider_ids`.
#[must_use]
pub fn pv_forecast_common_settings(
    provider_ids: &Arc<dyn PredictionProviderIds>,
    nested: &Nested<'_>,
) -> Arc<ModelClass> {
    let plane = nested.plane;
    let mut builder = settings_base_model(
        "PVForecastCommonSettings",
        "akkudoktoreos.prediction.pvforecast",
        "PV Forecast Configuration.",
    )
    .field(
        "provider",
        Type::optional(Type::Str),
        Field::default(Value::None).json_schema_extra(schema_extra(
            "PVForecast provider id of provider to be used.",
            Some(vec![Value::from("PVForecastAkkudoktor")]),
        )),
    );
    builder = nested_field(
        builder,
        "akkudoktor",
        nested.akkudoktor,
        "Akkudoktor forecast backend and local calibration settings",
    );
    builder = builder.field(
        "adaptive",
        Type::Model(Arc::clone(nested.adaptive)),
        factory_model(nested.adaptive).description(
            "Adaptive Akkudoktor: configure string measurements and independent reference \
             flags on the planes.",
        ),
    );
    for (name, class, description) in [
        (
            "pvforecastimport",
            nested.pvforecastimport,
            "PV forecast import provider settings",
        ),
        (
            "vrm",
            nested.vrm,
            "Victron Remote Management (VRM) provider settings",
        ),
        (
            "homeassistant",
            nested.homeassistant,
            "Home Assistant provider settings",
        ),
        ("pvlib", nested.pvlib, "PVLib provider settings"),
        ("pvnode", nested.pvnode, "PVNode provider settings"),
        (
            "forecastsolar",
            nested.forecastsolar,
            "ForecastSolar provider settings",
        ),
        ("solcast", nested.solcast, "Solcast provider settings"),
    ] {
        builder = nested_field(builder, name, class, description);
    }
    builder = builder
        .field(
            "planes",
            Type::optional(Type::list(Type::Model(Arc::clone(plane)))),
            Field::default(Value::None).json_schema_extra(schema_extra(
                "Plane configuration.",
                Some(vec![Value::List(vec![
                    str_dict(vec![
                        ("surface_tilt", Value::Float(10.0)),
                        ("surface_azimuth", Value::Float(180.0)),
                        (
                            "userhorizon",
                            Value::List(vec![
                                Value::Float(10.0),
                                Value::Float(20.0),
                                Value::Float(30.0),
                            ]),
                        ),
                        ("peakpower", Value::Float(5.0)),
                        ("pvtechchoice", Value::from("crystSi")),
                        ("mountingplace", Value::from("free")),
                        ("loss", Value::Float(14.0)),
                        ("trackingtype", Value::from(0_i64)),
                        ("optimal_surface_tilt", Value::Bool(false)),
                        ("optimalangles", Value::Bool(false)),
                        ("albedo", Value::None),
                        ("module_model", Value::None),
                        ("inverter_model", Value::None),
                        ("inverter_paco", Value::from(6000_i64)),
                        ("modules_per_string", Value::from(20_i64)),
                        ("strings_per_inverter", Value::from(2_i64)),
                    ]),
                    str_dict(vec![
                        ("surface_tilt", Value::Float(20.0)),
                        ("surface_azimuth", Value::Float(90.0)),
                        (
                            "userhorizon",
                            Value::List(vec![
                                Value::Float(5.0),
                                Value::Float(15.0),
                                Value::Float(25.0),
                            ]),
                        ),
                        ("peakpower", Value::Float(3.5)),
                        ("pvtechchoice", Value::from("crystSi")),
                        ("mountingplace", Value::from("free")),
                        ("loss", Value::Float(14.0)),
                        ("trackingtype", Value::from(1_i64)),
                        ("optimal_surface_tilt", Value::Bool(false)),
                        ("optimalangles", Value::Bool(false)),
                        ("albedo", Value::None),
                        ("module_model", Value::None),
                        ("inverter_model", Value::None),
                        ("inverter_paco", Value::from(4000_i64)),
                        ("modules_per_string", Value::from(20_i64)),
                        ("strings_per_inverter", Value::from(2_i64)),
                    ]),
                ])]),
            )),
        )
        .field(
            "max_planes",
            Type::optional(Type::Int),
            Field::default(Value::from(0_i64))
                .ge(0_i64)
                .json_schema_extra(schema_extra(
                    "Maximum number of planes that can be set",
                    Some(vec![Value::from(1_i64), Value::from(2_i64)]),
                )),
        );
    let builder = providers_computed(
        builder,
        provider_ids,
        ProviderKind::PVForecast,
        "Available PVForecast provider ids.",
    );
    planes_computed(builder)
        .model_validator(
            "migrate_local_akkudoktor_settings",
            ModelValidatorFn::Before(Arc::new(|data, _| normalize_akkudoktor_settings(data))),
        )
        .field_validator(
            &["provider"],
            "validate_provider",
            validate_provider(provider_ids, ProviderKind::PVForecast, "PV forecast"),
        )
        .build()
}

/// The planes of an instance: `self.planes` when it is a non-empty list.
fn planes(model: &ModelInstance) -> &[Value] {
    match model.get("planes") {
        Some(Value::List(planes)) => planes,
        _ => &[],
    }
}

/// `float(value)` of a validated number: an int beyond the floats raises
/// `OverflowError: int too large to convert to float`.
fn py_float(value: &Value) -> Result<Value, PyErrorValue> {
    match value {
        Value::Int(int) => int.to_f64().map(Value::Float).ok_or_else(|| PyErrorValue {
            class: "OverflowError".into(),
            message: "int too large to convert to float".into(),
        }),
        Value::Bool(flag) => Ok(Value::Float(if *flag { 1.0 } else { 0.0 })),
        other => Ok(other.clone()),
    }
}

/// One computed list per plane: the field `name` of each plane through `float()`, or
/// `default` where it is `None`; `as_is` keeps the value itself (the user horizon list).
fn per_plane(
    model: &ModelInstance,
    name: &str,
    default: &Value,
    as_is: bool,
) -> Result<Value, PyErrorValue> {
    let mut out = Vec::new();
    for plane in planes(model) {
        let value = match plane {
            Value::Model(plane) => plane.get(name).cloned().unwrap_or(Value::None),
            _ => Value::None,
        };
        out.push(match value {
            Value::None => default.clone(),
            value if as_is => value,
            value => py_float(&value)?,
        });
    }
    Ok(Value::List(out))
}

/// The computed fields over the planes, in the order of the class body.
fn planes_computed(builder: ModelBuilder) -> ModelBuilder {
    let floats = || Type::list(Type::Float);
    builder
        .try_computed_field(
            "planes_peakpower",
            floats(),
            Some("Compute a list of the peak power per active planes."),
            |model| per_plane(model, "peakpower", &Value::Float(5000.0), false),
        )
        .try_computed_field(
            "planes_azimuth",
            floats(),
            Some("Compute a list of the azimuths per active planes."),
            |model| per_plane(model, "surface_azimuth", &Value::Float(180.0), false),
        )
        .try_computed_field(
            "planes_tilt",
            floats(),
            Some("Compute a list of the tilts per active planes."),
            |model| per_plane(model, "surface_tilt", &Value::Float(30.0), false),
        )
        .try_computed_field(
            "planes_userhorizon",
            Type::Any,
            Some("Compute a list of the user horizon per active planes."),
            |model| {
                let flat = Value::List(vec![Value::Float(0.0), Value::Float(0.0)]);
                per_plane(model, "userhorizon", &flat, true)
            },
        )
        .try_computed_field(
            "planes_inverter_paco",
            Type::Any,
            Some("Compute a list of the maximum power rating of the inverter per active planes."),
            |model| per_plane(model, "inverter_paco", &Value::Float(25000.0), false),
        )
}
