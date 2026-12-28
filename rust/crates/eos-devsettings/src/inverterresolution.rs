//! `devices/settings/inverterresolution.py`: the effective inverter parameters from the
//! inverter profile, the profile adjustment and an operating point. Pure functions; the
//! curves of the profile adjustment are built by a [`CurveFactory`] argument
//! (`PrecomputedCurve.from_points`).

use std::fmt;
use std::sync::Arc;

use eos_pydantic::value::{ModelInstance, Value};

use crate::common::{field, float_of, float_str, instance};
use crate::profile::{Curve, CurveFactory, InverterProfile, ProfileError, VALUE_ERROR_CLASSES};

/// `INVERTER_DEFAULT_TEMPERATURE_DEGC`: the ambient temperature without a measurement.
pub const INVERTER_DEFAULT_TEMPERATURE_DEGC: f64 = 45.0;
/// `INVERTER_FALLBACK_NOMINAL_POWER_W`.
pub const INVERTER_FALLBACK_NOMINAL_POWER_W: f64 = 10000.0;
/// `INVERTER_FALLBACK_EFFICIENCY`.
pub const INVERTER_FALLBACK_EFFICIENCY: f64 = 1.0;
/// `f"{INVERTER_FALLBACK_NOMINAL_POWER_W:g}"`.
pub const INVERTER_FALLBACK_NOMINAL_POWER_G: &str = "10000";
/// `f"{INVERTER_FALLBACK_EFFICIENCY:g}"`.
pub const INVERTER_FALLBACK_EFFICIENCY_G: &str = "1";

/// What the inverter resolution raises.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InverterError {
    /// `InverterResolutionError(message)`, a `ValueError`.
    Resolution(String),
    /// A plain `ValueError(message)`: a curve without value (`_curve_value`) or invalid
    /// points (`PrecomputedCurve.from_points`).
    Value(String),
    /// Another exception (of the profile store, a division by zero).
    Other {
        /// The class name.
        class: String,
        /// The message.
        message: String,
    },
}

impl InverterError {
    /// Whether `except ValueError` catches the error.
    #[must_use]
    pub fn is_value_error(&self) -> bool {
        match self {
            Self::Resolution(_) | Self::Value(_) => true,
            Self::Other { class, .. } => VALUE_ERROR_CLASSES.contains(&class.as_str()),
        }
    }

    /// The class name of the Python exception.
    #[must_use]
    pub fn class_name(&self) -> &str {
        match self {
            Self::Resolution(_) => "InverterResolutionError",
            Self::Value(_) => "ValueError",
            Self::Other { class, .. } => class,
        }
    }

    /// The message, `str(exception)`.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::Resolution(message) | Self::Value(message) => message,
            Self::Other { message, .. } => message,
        }
    }
}

impl fmt::Display for InverterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for InverterError {}

impl eos_numeric::PyException for InverterError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Resolution(_) => "InverterResolutionError",
            Self::Value(_) => "ValueError",
            Self::Other { class, .. } => crate::common::static_class(class),
        }
    }
}

/// `InverterOperatingPoint`: the ambient temperature \[degC\].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct InverterOperatingPoint {
    /// `temperature_degC`.
    pub temperature_degc: f64,
}

impl Default for InverterOperatingPoint {
    /// The reference operating point: 45 degC.
    fn default() -> Self {
        Self {
            temperature_degc: INVERTER_DEFAULT_TEMPERATURE_DEGC,
        }
    }
}

/// `InverterOperatingParameters`: one consistent snapshot of the effective parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct InverterOperatingParameters {
    /// `temperature_degC`.
    pub temperature_degc: f64,
    /// `nominal_power_w`.
    pub nominal_power_w: f64,
    /// `power_fraction`: the derating at the temperature.
    pub power_fraction: f64,
    /// `max_power_w`.
    pub max_power_w: f64,
    /// `max_ac_charge_power_w`: 0 disables AC charging.
    pub max_ac_charge_power_w: f64,
    /// `ac_charge_limits_total_charge`.
    pub ac_charge_limits_total_charge: bool,
    /// `dc_to_ac_efficiency_curve`: over the load fraction of `max_power_w`.
    pub dc_to_ac_efficiency_curve: Vec<(f64, f64)>,
    /// `ac_to_dc_efficiency_curve`.
    pub ac_to_dc_efficiency_curve: Vec<(f64, f64)>,
    /// `dc_to_ac_efficiency`.
    pub dc_to_ac_efficiency: f64,
    /// `ac_to_dc_efficiency`.
    pub ac_to_dc_efficiency: f64,
    /// `standby_power_w`: 0 without profile.
    pub standby_power_w: f64,
}

/// `InverterProfileAdjustment` as the resolution reads it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct InverterAdjustment {
    /// `nominal_power_w`.
    pub nominal_power_w: Option<f64>,
    /// `max_power_w`.
    pub max_power_w: Option<f64>,
    /// `max_ac_charge_power_w`.
    pub max_ac_charge_power_w: Option<f64>,
    /// `ac_to_dc_efficiency`.
    pub ac_to_dc_efficiency: Option<f64>,
    /// `dc_to_ac_efficiency`.
    pub dc_to_ac_efficiency: Option<f64>,
    /// `dc_to_ac_efficiency_curve`.
    pub dc_to_ac_efficiency_curve: Option<Vec<(f64, f64)>>,
    /// `ac_charge_limits_total_charge`.
    pub ac_charge_limits_total_charge: Option<bool>,
}

/// The fields of `InverterCommonSettings` the resolution reads.
#[derive(Debug, Clone, PartialEq)]
pub struct InverterSettings {
    /// `device_id`.
    pub device_id: String,
    /// `inverter_profile`.
    pub inverter_profile: String,
    /// `dc_to_ac_efficiency_reference_load_fraction`.
    pub dc_to_ac_efficiency_reference_load_fraction: f64,
    /// `profile_adjustment`.
    pub adjustment: InverterAdjustment,
}

fn pairs(value: &Value) -> Option<Vec<(f64, f64)>> {
    match value {
        Value::List(points) | Value::Tuple(points) => Some(
            points
                .iter()
                .map(|point| match point {
                    Value::List(pair) | Value::Tuple(pair) if pair.len() == 2 => (
                        float_of(&pair[0]).unwrap_or(f64::NAN),
                        float_of(&pair[1]).unwrap_or(f64::NAN),
                    ),
                    _ => (f64::NAN, f64::NAN),
                })
                .collect(),
        ),
        _ => None,
    }
}

impl InverterSettings {
    /// Reads the fields of a validated `InverterCommonSettings` instance.
    #[must_use]
    pub fn from_instance(model: &ModelInstance) -> Self {
        let adjustment = instance(field(model, "profile_adjustment")).map_or_else(
            InverterAdjustment::default,
            |adjustment| InverterAdjustment {
                nominal_power_w: float_of(field(adjustment, "nominal_power_w")),
                max_power_w: float_of(field(adjustment, "max_power_w")),
                max_ac_charge_power_w: float_of(field(adjustment, "max_ac_charge_power_w")),
                ac_to_dc_efficiency: float_of(field(adjustment, "ac_to_dc_efficiency")),
                dc_to_ac_efficiency: float_of(field(adjustment, "dc_to_ac_efficiency")),
                dc_to_ac_efficiency_curve: pairs(field(adjustment, "dc_to_ac_efficiency_curve")),
                ac_charge_limits_total_charge: match field(
                    adjustment,
                    "ac_charge_limits_total_charge",
                ) {
                    Value::Bool(flag) => Some(*flag),
                    _ => None,
                },
            },
        );
        Self {
            device_id: field(model, "device_id").str(),
            inverter_profile: field(model, "inverter_profile").str(),
            dc_to_ac_efficiency_reference_load_fraction: float_of(field(
                model,
                "dc_to_ac_efficiency_reference_load_fraction",
            ))
            .unwrap_or(f64::NAN),
            adjustment,
        }
    }
}

/// `_resolution_error`.
fn resolution_error(settings: &InverterSettings, reason: &str) -> InverterError {
    InverterError::Resolution(format!("Inverter '{}': {reason}", settings.device_id))
}

/// An exception of the profile (a curve, the store) as the error of the resolution:
/// `InverterResolutionError` and `ValueError` as their variants, another class (`IndexError`,
/// a subclass of `ValueError`, which [`InverterError::is_value_error`] recognises) as it is.
pub(crate) fn lookup_error(error: ProfileError) -> InverterError {
    match error.class.as_str() {
        "InverterResolutionError" => InverterError::Resolution(error.message),
        "ValueError" => InverterError::Value(error.message),
        _ => InverterError::Other {
            class: error.class,
            message: error.message,
        },
    }
}

/// `a / b` of floats, `ZeroDivisionError` for a zero divisor.
fn true_div(a: f64, b: f64) -> Result<f64, InverterError> {
    eos_numeric::py::true_div(a, b).map_err(|error| InverterError::Other {
        class: "ZeroDivisionError".into(),
        message: error.to_string(),
    })
}

/// `_curve_over_max_power`: a profile curve over the load fraction of the maximum power.
pub fn curve_over_max_power(
    curve: &dyn Curve,
    scale: f64,
) -> Result<Vec<(f64, f64)>, InverterError> {
    let mut points: Vec<(f64, f64)> = curve
        .x()
        .iter()
        .zip(curve.y())
        .filter(|(x, _)| **x * scale < 1.0)
        .map(|(x, y)| (*x * scale, *y))
        .collect();
    let last = curve.y().last().copied().unwrap_or(f64::NAN);
    let end_value = curve.lookup(true_div(1.0, scale)?).map_err(lookup_error)?;
    points.push((1.0, end_value.unwrap_or(last)));
    if points.len() < 2 {
        points.insert(0, (0.0, curve.y().first().copied().unwrap_or(f64::NAN)));
    }
    Ok(points)
}

/// `x or y` of an `Optional[float]` for the truth test only: the value unless it is zero.
fn truthy(value: Option<f64>) -> Option<f64> {
    value.filter(|value| *value != 0.0)
}

/// `_adjusted_profile_values` applied with `dataclasses.replace`: the profile with the
/// curves and the flag of the profile adjustment.
///
/// A single efficiency replaces the curve of the profile by a constant one, unless the
/// profile scales its curves: then the losses are fitted at the installed limits before
/// temperature derating. Without profile the reference passes none and 0 W; the profile the
/// port passes there has `scale_efficiency_curves` unset.
fn adjusted_profile(
    settings: &InverterSettings,
    profile: &InverterProfile,
    nominal_power_w: f64,
    curves: &dyn CurveFactory,
) -> Result<InverterProfile, InverterError> {
    let mut profile = profile.clone();
    let adjustment = &settings.adjustment;
    let (mut dc_curve, mut ac_curve) = (None, None);
    if profile.scale_efficiency_curves && nominal_power_w > 0.0 {
        let output_w = eos_numeric::py::min(
            nominal_power_w,
            truthy(adjustment.max_power_w).unwrap_or(nominal_power_w),
        );
        let input_w = [
            profile.max_ac_charge_power_w,
            adjustment.max_ac_charge_power_w,
        ]
        .into_iter()
        .flatten()
        .fold(output_w, eos_numeric::py::min);
        if let Some(efficiency) = truthy(adjustment.dc_to_ac_efficiency)
            && adjustment.dc_to_ac_efficiency_curve.is_none()
        {
            dc_curve = Some(
                profile
                    .dc_to_ac_efficiency
                    .with_efficiency_at(output_w / nominal_power_w, efficiency)
                    .map_err(lookup_error)?,
            );
        }
        if let Some(efficiency) = truthy(adjustment.ac_to_dc_efficiency)
            && input_w > 0.0
        {
            ac_curve = Some(
                profile
                    .ac_to_dc_efficiency
                    .with_efficiency_at(input_w / nominal_power_w, efficiency)
                    .map_err(lookup_error)?,
            );
        }
    }
    if let Some(curve) = &adjustment.dc_to_ac_efficiency_curve {
        let (fractions, efficiencies): (Vec<f64>, Vec<f64>) = curve.iter().copied().unzip();
        profile.dc_to_ac_efficiency = curves
            .curve_from_points(&fractions, &efficiencies)
            .map_err(lookup_error)?;
    } else if let Some(constant) = truthy(adjustment.dc_to_ac_efficiency) {
        profile.dc_to_ac_efficiency = match dc_curve {
            Some(curve) => curve,
            None => curves
                .curve_from_points(&[0.0, 1.0], &[constant, constant])
                .map_err(lookup_error)?,
        };
    }
    if let Some(constant) = truthy(adjustment.ac_to_dc_efficiency) {
        profile.ac_to_dc_efficiency = match ac_curve {
            Some(curve) => curve,
            None => curves
                .curve_from_points(&[0.0, 1.0], &[constant, constant])
                .map_err(lookup_error)?,
        };
    }
    if let Some(flag) = adjustment.ac_charge_limits_total_charge {
        profile.ac_charge_limits_total_charge = flag;
    }
    Ok(profile)
}

/// `resolve_nominal_power_w`: profile adjustment, else profile.
///
/// # Errors
///
/// `InverterResolutionError` for a generic profile without adjustment.
pub fn resolve_nominal_power_w(
    settings: &InverterSettings,
    profile: &InverterProfile,
) -> Result<f64, InverterError> {
    if let Some(adjusted) = settings.adjustment.nominal_power_w {
        return Ok(adjusted);
    }
    if let Some(nominal) = profile.nominal_power_w {
        return Ok(nominal);
    }
    Err(resolution_error(
        settings,
        &format!(
            "inverter profile '{}' is generic and provides no nominal power; set \
             'profile_adjustment.nominal_power_w'.",
            settings.inverter_profile
        ),
    ))
}

/// `resolve_inverter_parameters`: the effective parameters at an operating point.
///
/// # Errors
///
/// `InverterResolutionError` if the nominal power cannot be resolved, or the inverter is
/// derated to zero power without `allow_zero_power`; the `ValueError` of a curve without
/// value at a query.
pub fn resolve_inverter_parameters(
    settings: &InverterSettings,
    profile: &InverterProfile,
    operating_point: &InverterOperatingPoint,
    allow_zero_power: bool,
    curves: &dyn CurveFactory,
) -> Result<InverterOperatingParameters, InverterError> {
    let adjustment = &settings.adjustment;
    let nominal_power_w = resolve_nominal_power_w(settings, profile)?;
    let profile = adjusted_profile(settings, profile, nominal_power_w, curves)?;
    let power_fraction = profile
        .power_fraction_at(operating_point.temperature_degc)
        .map_err(lookup_error)?;
    let mut max_power_w = nominal_power_w * power_fraction;
    if let Some(limit) = adjustment.max_power_w {
        max_power_w = eos_numeric::py::min(max_power_w, limit);
    }
    if max_power_w <= 0.0 {
        max_power_w = 0.0;
    }
    if max_power_w == 0.0 && !allow_zero_power {
        return Err(resolution_error(
            settings,
            &format!(
                "inverter profile '{}' allows no power at {} degC.",
                settings.inverter_profile,
                float_str(operating_point.temperature_degc)
            ),
        ));
    }
    let mut max_ac_charge_power_w = max_power_w;
    if let Some(limit) = profile.max_ac_charge_power_w {
        max_ac_charge_power_w = eos_numeric::py::min(max_ac_charge_power_w, limit * power_fraction);
    }
    if let Some(limit) = adjustment.max_ac_charge_power_w {
        max_ac_charge_power_w = eos_numeric::py::min(max_ac_charge_power_w, limit);
    }
    if adjustment.ac_to_dc_efficiency == Some(0.0) {
        max_ac_charge_power_w = 0.0;
    }
    let scale = if max_power_w > 0.0 {
        nominal_power_w / max_power_w
    } else {
        1.0
    };
    let dc_to_ac_curve = curve_over_max_power(profile.dc_to_ac_efficiency.as_ref(), scale)?;
    let ac_to_dc_curve = curve_over_max_power(profile.ac_to_dc_efficiency.as_ref(), scale)?;
    let reference_power_w = settings.dc_to_ac_efficiency_reference_load_fraction * max_power_w;
    let ac_charge_power_w = if max_ac_charge_power_w > 0.0 {
        max_ac_charge_power_w
    } else {
        max_power_w
    };
    let dc_to_ac_efficiency = profile
        .dc_to_ac_efficiency_at(true_div(reference_power_w, nominal_power_w)?)
        .map_err(lookup_error)?;
    let ac_to_dc_efficiency = profile
        .ac_to_dc_efficiency_at(true_div(ac_charge_power_w, nominal_power_w)?)
        .map_err(lookup_error)?;
    Ok(InverterOperatingParameters {
        temperature_degc: operating_point.temperature_degc,
        nominal_power_w,
        power_fraction,
        max_power_w,
        max_ac_charge_power_w,
        ac_charge_limits_total_charge: profile.ac_charge_limits_total_charge,
        dc_to_ac_efficiency_curve: dc_to_ac_curve,
        ac_to_dc_efficiency_curve: ac_to_dc_curve,
        dc_to_ac_efficiency,
        ac_to_dc_efficiency,
        standby_power_w: profile.standby_power_w,
    })
}

/// `resolve_inverter_parameters_without_profile`: the profile adjustment and the
/// fallback values, with a description of each fallback used.
///
/// # Errors
///
/// The `ValueError` of `PrecomputedCurve.from_points` (never for validated settings).
pub fn resolve_inverter_parameters_without_profile(
    settings: &InverterSettings,
    operating_point: &InverterOperatingPoint,
    curves: &dyn CurveFactory,
) -> Result<(InverterOperatingParameters, Vec<String>), InverterError> {
    let adjustment = &settings.adjustment;
    let mut defaults: Vec<String> = Vec::new();
    let nominal_power_w = adjustment.nominal_power_w.unwrap_or_else(|| {
        defaults.push(format!(
            "nominal power {INVERTER_FALLBACK_NOMINAL_POWER_G} W"
        ));
        INVERTER_FALLBACK_NOMINAL_POWER_W
    });
    let mut max_power_w = nominal_power_w;
    if let Some(limit) = adjustment.max_power_w {
        max_power_w = eos_numeric::py::min(max_power_w, limit);
    }
    let mut max_ac_charge_power_w = max_power_w;
    if let Some(limit) = adjustment.max_ac_charge_power_w {
        max_ac_charge_power_w = eos_numeric::py::min(max_ac_charge_power_w, limit);
    }
    if adjustment.ac_to_dc_efficiency == Some(0.0) {
        max_ac_charge_power_w = 0.0;
    }
    let dc_adjusted = adjustment.dc_to_ac_efficiency_curve.is_some()
        || adjustment.dc_to_ac_efficiency.is_some_and(|v| v != 0.0);
    let ac_adjusted = adjustment.ac_to_dc_efficiency.is_some_and(|v| v != 0.0);
    let efficiency = INVERTER_FALLBACK_EFFICIENCY;
    if !(dc_adjusted && ac_adjusted) {
        defaults.push(format!(
            "constant efficiency {INVERTER_FALLBACK_EFFICIENCY_G}"
        ));
    }
    let flat = curves
        .curve_from_points(&[0.0, 1.0], &[efficiency, efficiency])
        .map_err(lookup_error)?;
    let base = InverterProfile {
        inverter_model: String::new(),
        nominal_power_w: None,
        max_ac_charge_power_w: None,
        ac_charge_limits_total_charge: false,
        dc_to_ac_efficiency: Arc::clone(&flat),
        ac_to_dc_efficiency: flat,
        power_derating: None,
        standby_power_w: 0.0,
        scale_efficiency_curves: false,
    };
    let values = adjusted_profile(settings, &base, 0.0, curves)?;
    let scale = true_div(nominal_power_w, max_power_w)?;
    let reference = true_div(settings.dc_to_ac_efficiency_reference_load_fraction, scale)?;
    let parameters = InverterOperatingParameters {
        temperature_degc: operating_point.temperature_degc,
        nominal_power_w,
        power_fraction: 1.0,
        max_power_w,
        max_ac_charge_power_w,
        ac_charge_limits_total_charge: values.ac_charge_limits_total_charge,
        dc_to_ac_efficiency_curve: curve_over_max_power(
            values.dc_to_ac_efficiency.as_ref(),
            scale,
        )?,
        ac_to_dc_efficiency_curve: curve_over_max_power(
            values.ac_to_dc_efficiency.as_ref(),
            scale,
        )?,
        dc_to_ac_efficiency: values
            .dc_to_ac_efficiency
            .lookup(reference)
            .map_err(lookup_error)?
            .unwrap_or(f64::NAN),
        ac_to_dc_efficiency: values
            .ac_to_dc_efficiency
            .y()
            .first()
            .copied()
            .unwrap_or(f64::NAN),
        standby_power_w: 0.0,
    };
    Ok((parameters, defaults))
}

/// `check_inverter_adjustment`: a warning per installation limit above the nominal power.
#[must_use]
pub fn check_inverter_adjustment(
    settings: &InverterSettings,
    parameters: &InverterOperatingParameters,
) -> Vec<String> {
    let adjustment = &settings.adjustment;
    let mut warnings = Vec::new();
    for (name, limit_w) in [
        ("max_power_w", adjustment.max_power_w),
        ("max_ac_charge_power_w", adjustment.max_ac_charge_power_w),
    ] {
        if let Some(limit_w) = limit_w
            && limit_w > parameters.nominal_power_w
        {
            warnings.push(format!(
                "Inverter '{}': 'profile_adjustment.{name}' {} W is above the nominal power {} \
                 W and has no effect.",
                settings.device_id,
                float_str(limit_w),
                float_str(parameters.nominal_power_w)
            ));
        }
    }
    warnings
}
