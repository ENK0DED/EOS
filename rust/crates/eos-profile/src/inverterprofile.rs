//! Inverter profile documents and their runtime form (`inverterprofile.py`).

use std::sync::{Arc, OnceLock};

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::Value;

use crate::Error;
use crate::batteryprofile::{refuse_self_option, sorted_names_repr};
use crate::declare::{
    INVERTERPROFILE_MODULE, after, bool_field, extra, field, float_field, floats, floats_field,
    floats_value, model_after, optional_float_field, profile_model, required, str_field,
    value_error,
};
use crate::profilecurve::{
    CurveInterpolation, OutOfRangeBehavior, PrecomputedCurve, validate_curve_points,
};
use crate::profilestore::parametrized_profile_document;

// --------------------------------------------------------------------------------------
// Runtime form
// --------------------------------------------------------------------------------------

/// `_curve_value`: the value of a linear, clamped curve.
///
/// # Errors
///
/// `ValueError` `Curve has no value at {query}.` for a curve that rejects or does not
/// interpolate (never one of an inverter profile), and those of [`PrecomputedCurve::lookup`].
pub fn curve_value(curve: &PrecomputedCurve, query: f64) -> Result<f64, Error> {
    curve.lookup(query)?.ok_or_else(|| {
        Error::value(format!(
            "Curve has no value at {}.",
            eos_numeric::pyfmt::float_repr(query)
        ))
    })
}

/// Ready-to-use technical data of an inverter model (`@dataclass(frozen=True) InverterProfile`).
#[derive(Debug, Clone, PartialEq)]
pub struct InverterProfile {
    /// Model name.
    pub inverter_model: String,
    /// Nominal AC power [W], `None` for a generic profile.
    pub nominal_power_w: Option<f64>,
    /// AC charge power limit [W].
    pub max_ac_charge_power_w: Option<f64>,
    /// Whether the AC charge limit also limits PV charging.
    pub ac_charge_limits_total_charge: bool,
    /// DC→AC efficiency over the load fraction.
    pub dc_to_ac_efficiency: PrecomputedCurve,
    /// AC→DC efficiency over the load fraction.
    pub ac_to_dc_efficiency: PrecomputedCurve,
    /// Allowed fraction of the nominal power over the ambient temperature.
    pub power_derating: Option<PrecomputedCurve>,
    /// AC demand of the idle inverter [W].
    pub standby_power_w: f64,
    /// Whether a single efficiency adjustment scales the losses of the curves.
    pub scale_efficiency_curves: bool,
}

impl InverterProfile {
    /// `dc_to_ac_efficiency_at`.
    ///
    /// # Errors
    ///
    /// Those of [`curve_value`]: a NaN load fraction raises `IndexError`.
    pub fn dc_to_ac_efficiency_at(&self, load_fraction: f64) -> Result<f64, Error> {
        curve_value(&self.dc_to_ac_efficiency, load_fraction)
    }

    /// `ac_to_dc_efficiency_at`.
    ///
    /// # Errors
    ///
    /// Those of [`curve_value`].
    pub fn ac_to_dc_efficiency_at(&self, load_fraction: f64) -> Result<f64, Error> {
        curve_value(&self.ac_to_dc_efficiency, load_fraction)
    }

    /// `power_fraction_at`: 1.0 without a derating curve.
    ///
    /// # Errors
    ///
    /// Those of [`curve_value`].
    pub fn power_fraction_at(&self, temperature_deg_c: f64) -> Result<f64, Error> {
        match &self.power_derating {
            None => Ok(1.0),
            Some(curve) => curve_value(curve, temperature_deg_c),
        }
    }
}

// --------------------------------------------------------------------------------------
// The models
// --------------------------------------------------------------------------------------

/// The `description` field of the curves.
fn description_field(example: &str) -> Field {
    Field::default(Value::None).json_schema_extra(extra(
        "Free-form note about the source or meaning of this curve.",
        Some(vec![Value::from(example)]),
    ))
}

/// `InverterEfficiencyCurve`: efficiency over the load fraction.
pub fn inverter_efficiency_curve() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        profile_model(INVERTERPROFILE_MODULE, "InverterEfficiencyCurve")
            .field(
                "description",
                Type::optional(Type::Str),
                description_field("Datasheet efficiency curve at nominal DC voltage"),
            )
            .field(
                "load_fraction",
                Type::list(Type::Float),
                Field::required().min_length(2).json_schema_extra(extra(
                    "Strictly increasing load fraction breakpoints: AC power relative to \
                     the nominal power [0.0 ... ].",
                    Some(vec![floats_value(&[0.05, 0.1, 0.2, 0.5, 1.0])]),
                )),
            )
            .field(
                "efficiency",
                Type::list(Type::Float),
                Field::required().min_length(2).json_schema_extra(extra(
                    "Efficiency at each load fraction breakpoint (0.0 ... 1.0].",
                    Some(vec![floats_value(&[0.88, 0.93, 0.96, 0.97, 0.96])]),
                )),
            )
            .field_validator(
                &["load_fraction"],
                "_valid_load_fractions",
                after(|value| {
                    if floats(value).iter().any(|value| *value < 0.0) {
                        return Err(value_error(
                            "load fraction breakpoints must be non-negative",
                        ));
                    }
                    Ok(())
                }),
            )
            .field_validator(
                &["efficiency"],
                "_valid_efficiencies",
                after(|value| {
                    if floats(value)
                        .iter()
                        .any(|value| !(0.0 < *value && *value <= 1.0))
                    {
                        return Err(value_error("efficiency values must be in the range (0, 1]"));
                    }
                    Ok(())
                }),
            )
            .model_validator(
                "_valid_points",
                model_after(|model| {
                    let x = field(model, "load_fraction")
                        .map(floats)
                        .unwrap_or_default();
                    let y = field(model, "efficiency").map(floats).unwrap_or_default();
                    validate_curve_points(&x, &y, "load_fraction", "efficiency")
                        .map_err(|error| value_error(error.to_string()))
                }),
            )
            .build()
    })
}

/// `PowerDeratingCurve`: allowed power fraction over the ambient temperature.
pub fn power_derating_curve() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        profile_model(INVERTERPROFILE_MODULE, "PowerDeratingCurve")
            .field(
                "description",
                Type::optional(Type::Str),
                description_field("Datasheet derating at nominal DC voltage"),
            )
            .field(
                "temperature_degC",
                Type::list(Type::Float),
                Field::required().min_length(2).json_schema_extra(extra(
                    "Strictly increasing ambient temperature breakpoints [degC].",
                    Some(vec![floats_value(&[45.0, 60.0])]),
                )),
            )
            .field(
                "power_fraction",
                Type::list(Type::Float),
                Field::required().min_length(2).json_schema_extra(extra(
                    "Allowed fraction of the nominal power at each temperature breakpoint \
                     [0.0 ... 1.0].",
                    Some(vec![floats_value(&[1.0, 0.5])]),
                )),
            )
            .field_validator(
                &["power_fraction"],
                "_valid_power_fractions",
                after(|value| {
                    if floats(value)
                        .iter()
                        .any(|value| !(0.0 <= *value && *value <= 1.0))
                    {
                        return Err(value_error(
                            "power fraction values must be in the range [0, 1]",
                        ));
                    }
                    Ok(())
                }),
            )
            .model_validator(
                "_valid_points",
                model_after(|model| {
                    let x = field(model, "temperature_degC")
                        .map(floats)
                        .unwrap_or_default();
                    let y = field(model, "power_fraction")
                        .map(floats)
                        .unwrap_or_default();
                    validate_curve_points(&x, &y, "temperature_degC", "power_fraction")
                        .map_err(|error| value_error(error.to_string()))
                }),
            )
            .build()
    })
}

/// A positive, finite, optional float field.
fn positive_finite(description: &str, example: f64) -> Field {
    Field::default(Value::None)
        .gt(0)
        .allow_inf_nan(false)
        .json_schema_extra(extra(
            description,
            Some(vec![Value::None, Value::from(example)]),
        ))
}

/// `ProfileDocument[InverterProfile]`, the base of [`inverter_profile_settings`].
pub fn profile_document_of_inverter_profile() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| parametrized_profile_document("InverterProfile", INVERTERPROFILE_MODULE))
}

/// `InverterProfileSettings(ProfileBaseModel, ProfileDocument[InverterProfile])`: the
/// inverter profile document (kind `inverter`).
pub fn inverter_profile_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let curve =
            |description: &str| Field::required().json_schema_extra(extra(description, None));
        profile_model(INVERTERPROFILE_MODULE, "InverterProfileSettings")
            .subclass_of(profile_document_of_inverter_profile())
            .field(
                "schema_version",
                Type::Str,
                Field::default(Value::from("1.0")).json_schema_extra(extra(
                    "Version of this schema, for forward-compatibility.",
                    Some(vec![Value::from("1.0")]),
                )),
            )
            .field(
                "inverter_model",
                Type::Str,
                Field::required().min_length(1).json_schema_extra(extra(
                    "Model name of the inverter.",
                    Some(vec![Value::from("Generic hybrid inverter")]),
                )),
            )
            .field(
                "scale_efficiency_curves",
                Type::Bool,
                Field::default(Value::Bool(false)).json_schema_extra(extra(
                    "Use a single efficiency adjustment as the value at the configured maximum \
                     power for its direction. Scale the profile's loss fractions at other \
                     loads. False keeps single values constant.",
                    Some(vec![Value::Bool(true), Value::Bool(false)]),
                )),
            )
            .field(
                "standby_power_w",
                Type::Float,
                Field::default(Value::Float(0.0))
                    .ge(0)
                    .allow_inf_nan(false)
                    .json_schema_extra(extra(
                        "AC demand [W] of the idle inverter without PV generation or battery \
                         transfer. Set to zero when included in the load forecast. Active \
                         conversion losses are part of the efficiency curves.",
                        Some(vec![Value::Float(0.0), Value::Float(13.0)]),
                    )),
            )
            .field(
                "nominal_power_w",
                Type::optional(Type::Float),
                positive_finite(
                    "Nominal AC power of this inverter model [W]. Required for the profile \
                     of a specific model. A generic profile leaves it out; the inverter \
                     device then has to set 'profile_adjustment.nominal_power_w'.",
                    10000.0,
                ),
            )
            .field(
                "max_ac_charge_power_w",
                Type::optional(Type::Float),
                positive_finite(
                    "AC charge power limit of this inverter model [W]: the maximum AC power \
                     drawn from the grid to charge the battery. None if only the nominal \
                     power limits AC charging.",
                    5000.0,
                ),
            )
            .field(
                "ac_charge_limits_total_charge",
                Type::Bool,
                Field::default(Value::Bool(false)).json_schema_extra(extra(
                    "Whether the AC charge power limit also limits PV charging of the \
                     battery in the same slot. False if PV can charge the battery on top \
                     of the AC charge power.",
                    Some(vec![Value::Bool(false)]),
                )),
            )
            .field(
                "dc_to_ac_efficiency",
                Type::Model(Arc::clone(inverter_efficiency_curve())),
                curve("DC→AC efficiency (battery discharge) over the load fraction."),
            )
            .field(
                "ac_to_dc_efficiency",
                Type::Model(Arc::clone(inverter_efficiency_curve())),
                curve("AC→DC efficiency (battery charge from the grid) over the load fraction."),
            )
            .field(
                "power_derating",
                Type::optional(Type::Model(Arc::clone(power_derating_curve()))),
                Field::default(Value::None).json_schema_extra(extra(
                    "Allowed fraction of the nominal power over the ambient temperature. \
                     None if the inverter is not derated.",
                    None,
                )),
            )
            .build()
    })
}

// --------------------------------------------------------------------------------------
// Typed views and compilation
// --------------------------------------------------------------------------------------

/// `to_curve` of a validated `InverterEfficiencyCurve` or `PowerDeratingCurve`: a
/// linear, clamped curve of the two named fields.
///
/// # Errors
///
/// `Error::Undefined` for a value that validation did not produce.
pub fn to_curve(model: &Value, x_name: &str, y_name: &str) -> Result<PrecomputedCurve, Error> {
    PrecomputedCurve::from_points(
        &floats_field(model, x_name)?,
        &floats_field(model, y_name)?,
        CurveInterpolation::Linear,
        OutOfRangeBehavior::ClampToNearest,
    )
}

/// `InverterEfficiencyCurve.to_curve`.
///
/// # Errors
///
/// See [`to_curve`].
pub fn efficiency_to_curve(model: &Value) -> Result<PrecomputedCurve, Error> {
    to_curve(model, "load_fraction", "efficiency")
}

/// `PowerDeratingCurve.to_curve`.
///
/// # Errors
///
/// See [`to_curve`].
pub fn derating_to_curve(model: &Value) -> Result<PrecomputedCurve, Error> {
    to_curve(model, "temperature_degC", "power_fraction")
}

/// `compile_inverter_profile`: a validated `InverterProfileSettings` precomputed.
///
/// # Errors
///
/// `Error::Undefined` for a value that validation did not produce.
pub fn compile_inverter_profile(document: &Value) -> Result<InverterProfile, Error> {
    let derating = match required(document, "power_derating")? {
        Value::None => None,
        curve => Some(derating_to_curve(curve)?),
    };
    Ok(InverterProfile {
        inverter_model: str_field(document, "inverter_model")?,
        nominal_power_w: optional_float_field(document, "nominal_power_w")?,
        max_ac_charge_power_w: optional_float_field(document, "max_ac_charge_power_w")?,
        ac_charge_limits_total_charge: bool_field(document, "ac_charge_limits_total_charge")?,
        dc_to_ac_efficiency: efficiency_to_curve(required(document, "dc_to_ac_efficiency")?)?,
        ac_to_dc_efficiency: efficiency_to_curve(required(document, "ac_to_dc_efficiency")?)?,
        power_derating: derating,
        standby_power_w: float_field(document, "standby_power_w")?,
        scale_efficiency_curves: bool_field(document, "scale_efficiency_curves")?,
    })
}

/// `InverterProfileSettings.compile_profile(**options)`.
///
/// # Errors
///
/// Python's `TypeError` of the call for an option named `self`, `TypeError` `Unknown
/// inverter profile options: [...]` for any other option, then those of
/// [`compile_inverter_profile`].
pub fn compile_profile(document: &Value, options: &[String]) -> Result<InverterProfile, Error> {
    refuse_self_option("InverterProfileSettings", options)?;
    if !options.is_empty() {
        return Err(Error::type_error(format!(
            "Unknown inverter profile options: {}",
            sorted_names_repr(options)
        )));
    }
    compile_inverter_profile(document)
}
