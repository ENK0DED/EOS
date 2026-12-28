//! `devices/settings/batteryresolution.py`: the effective battery parameters from the
//! battery profile, the profile adjustment and an operating point. Pure functions.

use std::fmt;
use std::sync::Arc;

use eos_pydantic::value::{Int, ModelInstance, Value};
use num_bigint::BigInt;
use num_traits::FromPrimitive;

use crate::batterysettings::{BATTERY_DEFAULT_PROFILE, FALLBACK_PROFILE_ATTRIBUTE};
use crate::common::{field, float_of, float_str, instance, int_of};
use crate::profile::{BatteryProfile, Curve, ProfileError, VALUE_ERROR_CLASSES};

/// `BATTERY_DEFAULT_SOC_FACTOR`: the SoC of the reference operating point.
pub const BATTERY_DEFAULT_SOC_FACTOR: f64 = 0.5;
/// `BATTERY_DEFAULT_TEMPERATURE_DEGC`: the temperature of the reference operating point.
pub const BATTERY_DEFAULT_TEMPERATURE_DEGC: f64 = 25.0;
/// `BATTERY_FALLBACK_CAPACITY_WH`.
pub const BATTERY_FALLBACK_CAPACITY_WH: i64 = 8000;
/// `BATTERY_FALLBACK_MAX_CHARGE_POWER_W`.
pub const BATTERY_FALLBACK_MAX_CHARGE_POWER_W: f64 = 5000.0;
/// `BATTERY_FALLBACK_MAX_DISCHARGE_POWER_W`.
pub const BATTERY_FALLBACK_MAX_DISCHARGE_POWER_W: f64 = 5000.0;
/// `BATTERY_FALLBACK_CHARGING_EFFICIENCY`.
pub const BATTERY_FALLBACK_CHARGING_EFFICIENCY: f64 = 0.88;
/// `BATTERY_FALLBACK_DISCHARGING_EFFICIENCY`.
pub const BATTERY_FALLBACK_DISCHARGING_EFFICIENCY: f64 = 0.88;
/// `BATTERY_GENERIC_MAX_CHARGE_POWER_W`.
pub const BATTERY_GENERIC_MAX_CHARGE_POWER_W: f64 = BATTERY_FALLBACK_MAX_CHARGE_POWER_W;
/// `BATTERY_GENERIC_MAX_DISCHARGE_POWER_W`.
pub const BATTERY_GENERIC_MAX_DISCHARGE_POWER_W: f64 = BATTERY_FALLBACK_MAX_DISCHARGE_POWER_W;
/// `BATTERY_DEFAULT_FULL_CHARGE_DETECT_PERCENTAGE`.
pub const BATTERY_DEFAULT_FULL_CHARGE_DETECT_PERCENTAGE: i64 = 99;
/// `BATTERY_SOC_TABLE_POINTS`: one power limit per SoC percent, 0 % ... 100 %.
pub const BATTERY_SOC_TABLE_POINTS: i64 = 101;

/// `BATTERY_EFFICIENCY_CURVE_FRACTIONS`: `tuple(i / 20 for i in range(21))`.
#[must_use]
pub fn battery_efficiency_curve_fractions() -> Vec<f64> {
    (0..21).map(|i| f64::from(i) / 20.0).collect()
}

/// What the resolution raises.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatteryError {
    /// `BatteryResolutionError(message)`, a `ValueError`.
    Resolution(String),
    /// `BatterySocRangeError(message)`, a `BatteryResolutionError`.
    SocRange(String),
    /// A plain `ValueError(message)` (`profile_limit_to_power_w`).
    Value(String),
    /// Another exception: `OverflowError` and `ValueError` of `round()` of a profile value,
    /// or an exception of the profile store other than `OSError` and `ValueError`.
    Other {
        /// The class name.
        class: String,
        /// The message.
        message: String,
    },
}

impl BatteryError {
    /// Whether `except ValueError` catches the error.
    #[must_use]
    pub fn is_value_error(&self) -> bool {
        match self {
            Self::Resolution(_) | Self::SocRange(_) | Self::Value(_) => true,
            Self::Other { class, .. } => VALUE_ERROR_CLASSES.contains(&class.as_str()),
        }
    }

    /// Whether `except BatteryResolutionError` catches the error.
    #[must_use]
    pub fn is_resolution_error(&self) -> bool {
        matches!(self, Self::Resolution(_) | Self::SocRange(_))
    }

    /// The class name of the Python exception.
    #[must_use]
    pub fn class_name(&self) -> &str {
        match self {
            Self::Resolution(_) => "BatteryResolutionError",
            Self::SocRange(_) => "BatterySocRangeError",
            Self::Value(_) => "ValueError",
            Self::Other { class, .. } => class,
        }
    }

    /// The message, `str(exception)`.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::Resolution(message) | Self::SocRange(message) | Self::Value(message) => message,
            Self::Other { message, .. } => message,
        }
    }
}

impl fmt::Display for BatteryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for BatteryError {}

/// `BatteryOperatingPoint`: the operating point the profile is evaluated at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatteryOperatingPoint {
    /// `temperature_degC`.
    pub temperature_degc: f64,
    /// `soc_factor` \[0.0 ... 1.0\].
    pub soc_factor: f64,
    /// `charge_power_w`: positive magnitude, `None` if not charging.
    pub charge_power_w: Option<f64>,
    /// `discharge_power_w`: positive magnitude, `None` if not discharging.
    pub discharge_power_w: Option<f64>,
}

impl Default for BatteryOperatingPoint {
    /// The reference operating point: 25 degC, SoC 0.5, no power.
    fn default() -> Self {
        Self {
            temperature_degc: BATTERY_DEFAULT_TEMPERATURE_DEGC,
            soc_factor: BATTERY_DEFAULT_SOC_FACTOR,
            charge_power_w: None,
            discharge_power_w: None,
        }
    }
}

/// `BatteryOperatingParameters`: one consistent snapshot of the effective parameters.
#[derive(Clone)]
pub struct BatteryOperatingParameters {
    /// `temperature_degC`.
    pub temperature_degc: f64,
    /// `soc_factor`.
    pub soc_factor: f64,
    /// `capacity_wh`: a Python int of any size.
    pub capacity_wh: Int,
    /// `charging_efficiency`.
    pub charging_efficiency: f64,
    /// `discharging_efficiency`.
    pub discharging_efficiency: f64,
    /// `max_charge_power_w`.
    pub max_charge_power_w: f64,
    /// `max_discharge_power_w`.
    pub max_discharge_power_w: f64,
    /// `min_soc_percentage`.
    pub min_soc_percentage: i64,
    /// `max_soc_percentage`.
    pub max_soc_percentage: i64,
    /// `profile`: the profile it was resolved from, `None` without profile. Not compared.
    pub profile: Option<Arc<dyn BatteryProfile>>,
}

impl fmt::Debug for BatteryOperatingParameters {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("BatteryOperatingParameters")
            .field("temperature_degc", &self.temperature_degc)
            .field("soc_factor", &self.soc_factor)
            .field("capacity_wh", &self.capacity_wh)
            .field("charging_efficiency", &self.charging_efficiency)
            .field("discharging_efficiency", &self.discharging_efficiency)
            .field("max_charge_power_w", &self.max_charge_power_w)
            .field("max_discharge_power_w", &self.max_discharge_power_w)
            .field("min_soc_percentage", &self.min_soc_percentage)
            .field("max_soc_percentage", &self.max_soc_percentage)
            .finish_non_exhaustive()
    }
}

/// `BatteryFullCharge`: the effective periodic full charge policy.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatteryFullCharge {
    /// `interval_days`, `None` if disabled.
    pub interval_days: Option<f64>,
    /// `soc_percentage`.
    pub soc_percentage: i64,
    /// `detect_percentage`.
    pub detect_percentage: i64,
}

/// `BatteryPowerCurves`: the power limits per SoC percent and the efficiency curves at one
/// temperature.
#[derive(Debug, Clone, PartialEq)]
pub struct BatteryPowerCurves {
    /// `temperature_degC`.
    pub temperature_degc: f64,
    /// `charge_power_limit_w_by_soc`: 101 values.
    pub charge_power_limit_w_by_soc: Vec<f64>,
    /// `discharge_power_limit_w_by_soc`.
    pub discharge_power_limit_w_by_soc: Vec<f64>,
    /// `max_charge_power_w`.
    pub max_charge_power_w: f64,
    /// `max_discharge_power_w`.
    pub max_discharge_power_w: f64,
    /// `charging_efficiency_curve`: `(power_fraction, efficiency)` points.
    pub charging_efficiency_curve: Option<Vec<(f64, f64)>>,
    /// `discharging_efficiency_curve`.
    pub discharging_efficiency_curve: Option<Vec<(f64, f64)>>,
}

// ---------------------------------------------------------------------------
// The settings the resolution reads
// ---------------------------------------------------------------------------

/// `BatteryProfileAdjustment` as the resolution reads it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BatteryAdjustment {
    /// `nominal_capacity_wh`: a Python int of any size.
    pub nominal_capacity_wh: Option<Int>,
    /// `max_charge_power_w`.
    pub max_charge_power_w: Option<f64>,
    /// `max_discharge_power_w`.
    pub max_discharge_power_w: Option<f64>,
    /// `full_charge_interval_days`.
    pub full_charge_interval_days: Option<f64>,
    /// `full_charge_detect_percentage`.
    pub full_charge_detect_percentage: Option<i64>,
    /// `charge_efficiency`.
    pub charge_efficiency: Option<f64>,
    /// `discharge_efficiency`.
    pub discharge_efficiency: Option<f64>,
}

/// The fields of `BatteriesCommonSettings` the resolution reads.
#[derive(Debug, Clone, PartialEq)]
pub struct BatterySettings {
    /// `device_id`.
    pub device_id: String,
    /// `battery_profile`.
    pub battery_profile: String,
    /// `_fallback_profile`: the packaged profile that replaces an unusable one.
    pub fallback_profile: String,
    /// `min_soc_percentage`.
    pub min_soc_percentage: i64,
    /// `max_soc_percentage`.
    pub max_soc_percentage: i64,
    /// `full_charge_soc_percentage`.
    pub full_charge_soc_percentage: i64,
    /// `profile_adjustment`.
    pub adjustment: BatteryAdjustment,
}

fn optional_int(model: &ModelInstance, name: &str) -> Result<Option<i64>, BatteryError> {
    match field(model, name) {
        Value::None => Ok(None),
        value => int_of(value).map(Some).ok_or_else(|| not_ported(name)),
    }
}

fn optional_float(model: &ModelInstance, name: &str) -> Option<f64> {
    float_of(field(model, name))
}

fn not_ported(name: &str) -> BatteryError {
    BatteryError::Other {
        class: "OverflowError".into(),
        message: format!("{name}: an int beyond 64 bits is not ported"),
    }
}

impl BatterySettings {
    /// Reads the fields of a validated `BatteriesCommonSettings` instance.
    ///
    /// # Errors
    ///
    /// An int field other than `nominal_capacity_wh` beyond 64 bits or missing (only an
    /// instance of `model_construct`; validation bounds them): a typed `OverflowError`.
    pub fn from_instance(model: &ModelInstance) -> Result<Self, BatteryError> {
        let text = |name: &str| field(model, name).as_str_like().unwrap_or("").to_owned();
        let int = |name: &str| optional_int(model, name)?.ok_or_else(|| not_ported(name));
        let adjustment = match instance(field(model, "profile_adjustment")) {
            Some(adjustment) => BatteryAdjustment {
                nominal_capacity_wh: match field(adjustment, "nominal_capacity_wh") {
                    Value::Int(capacity) => Some(capacity.clone()),
                    Value::Bool(flag) => Some(Int::Small(i64::from(*flag))),
                    _ => None,
                },
                max_charge_power_w: optional_float(adjustment, "max_charge_power_w"),
                max_discharge_power_w: optional_float(adjustment, "max_discharge_power_w"),
                full_charge_interval_days: optional_float(adjustment, "full_charge_interval_days"),
                full_charge_detect_percentage: optional_int(
                    adjustment,
                    "full_charge_detect_percentage",
                )?,
                charge_efficiency: optional_float(adjustment, "charge_efficiency"),
                discharge_efficiency: optional_float(adjustment, "discharge_efficiency"),
            },
            None => BatteryAdjustment::default(),
        };
        Ok(Self {
            device_id: text("device_id"),
            battery_profile: text("battery_profile"),
            fallback_profile: model
                .private
                .iter()
                .flatten()
                .find(|(name, _)| name == FALLBACK_PROFILE_ATTRIBUTE)
                .and_then(|(_, profile)| profile.as_str_like())
                .unwrap_or(BATTERY_DEFAULT_PROFILE)
                .to_owned(),
            min_soc_percentage: int("min_soc_percentage")?,
            max_soc_percentage: int("max_soc_percentage")?,
            full_charge_soc_percentage: int("full_charge_soc_percentage")?,
            adjustment,
        })
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// `_resolution_error`: an error naming the battery.
fn resolution_error(settings: &BatterySettings, reason: &str) -> BatteryError {
    BatteryError::Resolution(format!("Battery '{}': {reason}", settings.device_id))
}

/// A finite float whose whole part does not fit 64 bits: Python returns a larger int, the
/// port a typed error instead of the panic of `eos_numeric::py::floor`.
fn check_int_range(value: f64) -> Result<(), BatteryError> {
    // 2^63 as a float; every float below it in magnitude rounds into i64.
    const LIMIT: f64 = 9_223_372_036_854_775_808.0;
    if value.is_finite() && (value >= LIMIT || value < -LIMIT) {
        return Err(not_ported("technical SoC bound"));
    }
    Ok(())
}

/// `math.ceil` of a float, raising as Python does.
fn py_ceil(value: f64) -> Result<i64, BatteryError> {
    check_int_range(value)?;
    eos_numeric::py::ceil(value).map_err(|error| BatteryError::Other {
        class: eos_numeric::PyException::class_name(&error).into(),
        message: error.to_string(),
    })
}

/// `math.floor` of a float, raising as Python does.
fn py_floor(value: f64) -> Result<i64, BatteryError> {
    check_int_range(value)?;
    eos_numeric::py::floor(value).map_err(|error| BatteryError::Other {
        class: eos_numeric::PyException::class_name(&error).into(),
        message: error.to_string(),
    })
}

/// `resolve_soc_range`: the SoC range of the settings within the technical bounds of the
/// profile, rounded inwards.
///
/// # Errors
///
/// `BatterySocRangeError` for an empty range; the exception of `math.ceil` / `math.floor`
/// of a technical bound that is NaN or infinite.
pub fn resolve_soc_range(
    settings: &BatterySettings,
    profile: Option<&dyn BatteryProfile>,
) -> Result<(i64, i64), BatteryError> {
    let (mut min_soc, mut max_soc) = (settings.min_soc_percentage, settings.max_soc_percentage);
    if min_soc > max_soc {
        return Err(BatteryError::SocRange(format!(
            "Battery '{}': the SoC range is empty: min_soc_percentage is above \
             max_soc_percentage.",
            settings.device_id
        )));
    }
    if let Some(profile) = profile {
        min_soc = eos_numeric::py::max(min_soc, py_ceil(profile.technical_min_soc_percent())?);
        max_soc = eos_numeric::py::min(max_soc, py_floor(profile.technical_max_soc_percent())?);
        if min_soc > max_soc {
            return Err(BatteryError::SocRange(format!(
                "Battery '{}': the SoC range is empty: min_soc_percentage ... \
                 max_soc_percentage has nothing in common with the technical SoC bounds of \
                 the battery profile.",
                settings.device_id
            )));
        }
    }
    Ok((min_soc, max_soc))
}

/// `profile_limit_to_power_w`: a profile limit in its unit as power \[W\].
///
/// # Errors
///
/// `ValueError` for an unsupported unit, or a limit in A without nominal voltage.
pub fn profile_limit_to_power_w(
    limit: f64,
    profile: &dyn BatteryProfile,
    capacity_wh: &Int,
) -> Result<f64, BatteryError> {
    match profile.limit_unit() {
        "C-rate" => Ok(limit * int_to_float(capacity_wh)?),
        "W" => Ok(limit),
        "A" => match profile.nominal_voltage_v() {
            None => Err(BatteryError::Value(format!(
                "Battery profile '{}' has limits in A but no nominal_voltage_v to convert them \
                 to power.",
                profile.battery_model()
            ))),
            Some(voltage) => Ok(limit * voltage),
        },
        unit => Err(BatteryError::Value(format!(
            "Unsupported limit unit '{unit}' in battery profile."
        ))),
    }
}

/// `_installation_cap_w`: the power limit of the installation, `None` for no limit.
fn installation_cap_w(
    profile: &dyn BatteryProfile,
    adjusted_cap_w: Option<f64>,
    profile_cap_w: Option<f64>,
    generic_default_w: f64,
) -> Option<f64> {
    if adjusted_cap_w.is_some() {
        return adjusted_cap_w;
    }
    if profile.nominal_capacity_wh().is_none() && profile_cap_w.is_none() {
        return Some(generic_default_w);
    }
    None
}

/// `_limited_power_w`: a profile limit in watts, capped by the profile and the installation.
fn limited_power_w(
    limit: f64,
    profile: &dyn BatteryProfile,
    capacity_wh: &Int,
    profile_cap_w: Option<f64>,
    installation_cap_w: Option<f64>,
) -> Result<f64, BatteryError> {
    let mut power_w = profile_limit_to_power_w(limit, profile, capacity_wh)?;
    if let Some(cap) = profile_cap_w {
        power_w = eos_numeric::py::min(power_w, cap);
    }
    if let Some(cap) = installation_cap_w {
        power_w = eos_numeric::py::min(power_w, cap);
    }
    Ok(power_w)
}

/// `profile.efficiency_reference_capacity_wh or capacity_wh`: the capacity the C-rates of
/// the efficiency curves refer to.
fn efficiency_capacity_wh(profile: &dyn BatteryProfile, capacity_wh: &Int) -> Int {
    profile
        .efficiency_reference_capacity_wh()
        .filter(|reference_wh| *reference_wh != Int::Small(0))
        .unwrap_or_else(|| capacity_wh.clone())
}

/// The charge and the discharge curve of a device; `None` where the profile's applies.
type DeviceCurves = (Option<Arc<dyn Curve>>, Option<Arc<dyn Curve>>);

/// `_device_efficiency_curves`: the charge and the discharge curve scaled to the single
/// efficiencies of the adjustment, at the installed limits at 25 degC and 50 % SoC. `None`
/// where the curve of the profile applies as it is.
fn device_efficiency_curves(
    settings: &BatterySettings,
    profile: &dyn BatteryProfile,
    capacity_wh: &Int,
) -> Result<DeviceCurves, BatteryError> {
    let adjustment = &settings.adjustment;
    if !profile.scale_efficiency_curves() {
        return Ok((None, None));
    }
    let reference_wh = efficiency_capacity_wh(profile, capacity_wh);
    let mut charge = None;
    if let Some(efficiency) = adjustment.charge_efficiency {
        let limit = profile
            .max_charge_crate(BATTERY_DEFAULT_TEMPERATURE_DEGC, 50.0)
            .map_err(lookup_error)?;
        let power_w = limited_power_w(
            limit.unwrap_or(0.0),
            profile,
            capacity_wh,
            profile.max_charge_power_w(),
            installation_cap_w(
                profile,
                adjustment.max_charge_power_w,
                profile.max_charge_power_w(),
                BATTERY_GENERIC_MAX_CHARGE_POWER_W,
            ),
        )?;
        charge = Some(
            profile
                .charge_efficiency()
                .with_efficiency_at(true_div(power_w, &reference_wh)?, efficiency)
                .map_err(lookup_error)?,
        );
    }
    let mut discharge = None;
    if let Some(efficiency) = adjustment.discharge_efficiency {
        let limit = profile
            .max_discharge_crate(BATTERY_DEFAULT_TEMPERATURE_DEGC, 50.0)
            .map_err(lookup_error)?;
        let power_w = limited_power_w(
            limit.unwrap_or(0.0),
            profile,
            capacity_wh,
            profile.max_discharge_power_w(),
            installation_cap_w(
                profile,
                adjustment.max_discharge_power_w,
                profile.max_discharge_power_w(),
                BATTERY_GENERIC_MAX_DISCHARGE_POWER_W,
            ),
        )?;
        discharge = Some(
            profile
                .discharge_efficiency()
                .with_efficiency_at(true_div(power_w, &reference_wh)?, efficiency)
                .map_err(lookup_error)?,
        );
    }
    Ok((charge, discharge))
}

/// `_efficiency_at_power`: the efficiency of a curve at the measured, else the maximum power.
///
/// # Errors
///
/// `ZeroDivisionError` of `power_w / capacity_wh` for a capacity of 0 (the settings refuse
/// it, a caller can pass it).
fn efficiency_at_power(
    curve: &dyn Curve,
    measured_power_w: Option<f64>,
    max_power_w: f64,
    capacity_wh: &Int,
) -> Result<f64, BatteryError> {
    let power_w = measured_power_w.unwrap_or(max_power_w);
    if power_w <= 0.0 {
        return first(curve.y());
    }
    let c_rate = true_div(power_w, capacity_wh)?;
    if let Some(efficiency) = curve.lookup(c_rate).map_err(lookup_error)? {
        return Ok(efficiency);
    }
    // min(range(len(curve.c_rate)), key=lambda i: abs(curve.c_rate[i] - c_rate)): the first
    // index of the smallest distance; a NaN distance never replaces the current one.
    let c_rates = curve.x();
    let mut nearest = 0;
    for index in 1..c_rates.len() {
        if (c_rates[index] - c_rate).abs() < (c_rates[nearest] - c_rate).abs() {
            nearest = index;
        }
    }
    if c_rates.is_empty() {
        return Err(BatteryError::Other {
            class: "ValueError".into(),
            message: "min() iterable argument is empty".into(),
        });
    }
    curve.y().get(nearest).copied().ok_or_else(index_error)
}

fn first(values: &[f64]) -> Result<f64, BatteryError> {
    values.first().copied().ok_or_else(index_error)
}

/// An exception of the profile (a lookup, the store) as the error of the resolution: the
/// resolution errors and `ValueError` as their variants, another class (a subclass of
/// `ValueError` among them, which [`BatteryError::is_value_error`] recognises) as it is.
pub(crate) fn lookup_error(error: ProfileError) -> BatteryError {
    match error.class.as_str() {
        "BatteryResolutionError" => BatteryError::Resolution(error.message),
        "BatterySocRangeError" => BatteryError::SocRange(error.message),
        "ValueError" => BatteryError::Value(error.message),
        _ => BatteryError::Other {
            class: error.class,
            message: error.message,
        },
    }
}

fn index_error() -> BatteryError {
    BatteryError::Other {
        class: "IndexError".into(),
        message: "tuple index out of range".into(),
    }
}

/// `float(capacity_wh)` of Python, which a float operation with the int takes.
///
/// # Errors
///
/// `OverflowError("int too large to convert to float")` above the largest float.
pub fn int_to_float(capacity_wh: &Int) -> Result<f64, BatteryError> {
    capacity_wh.to_f64().ok_or_else(|| BatteryError::Other {
        class: "OverflowError".into(),
        message: "int too large to convert to float".into(),
    })
}

/// `power_w / capacity_wh` of a float and an int: the int is converted first.
fn true_div(numerator: f64, capacity_wh: &Int) -> Result<f64, BatteryError> {
    eos_numeric::py::true_div(numerator, int_to_float(capacity_wh)?).map_err(|error| {
        BatteryError::Other {
            class: "ZeroDivisionError".into(),
            message: error.to_string(),
        }
    })
}

// ---------------------------------------------------------------------------
// Resolution
// ---------------------------------------------------------------------------

/// `resolve_nominal_capacity_wh`: profile adjustment, else profile (rounded, at least 1).
///
/// # Errors
///
/// `BatteryResolutionError` for a generic profile without adjustment; the exception of
/// `round()` of a capacity that is NaN or infinite.
pub fn resolve_nominal_capacity_wh(
    settings: &BatterySettings,
    profile: &dyn BatteryProfile,
) -> Result<Int, BatteryError> {
    if let Some(adjusted) = &settings.adjustment.nominal_capacity_wh {
        return Ok(adjusted.clone());
    }
    if let Some(capacity) = profile.nominal_capacity_wh() {
        let rounded = py_round_int(capacity)?;
        // max(1, round(capacity)): a tiny capacity is never rounded down to 0.
        return Ok(if rounded < Int::Small(1) {
            Int::Small(1)
        } else {
            rounded
        });
    }
    Err(resolution_error(
        settings,
        &format!(
            "battery profile '{}' is generic and provides no nominal capacity; set \
             'profile_adjustment.nominal_capacity_wh'.",
            settings.battery_profile
        ),
    ))
}

/// `round(x)` of a float: the int of any size, halves to even.
///
/// # Errors
///
/// `ValueError` for NaN, `OverflowError` for an infinity.
fn py_round_int(x: f64) -> Result<Int, BatteryError> {
    if x.is_nan() {
        return Err(BatteryError::Other {
            class: "ValueError".into(),
            message: "cannot convert float NaN to integer".into(),
        });
    }
    if x.is_infinite() {
        return Err(BatteryError::Other {
            class: "OverflowError".into(),
            message: "cannot convert float infinity to integer".into(),
        });
    }
    match eos_numeric::py::round(x) {
        Some(rounded) => Ok(Int::Small(rounded)),
        // Beyond 64 bits a float is an integer already: `round(x) == x`.
        None => BigInt::from_f64(x)
            .map(Int::from_big)
            .ok_or_else(|| not_ported("nominal_capacity_wh")),
    }
}

/// `resolve_full_charge`: the periodic full charge policy, profile adjustment else profile.
///
/// # Errors
///
/// The exception of `math.floor` of a technical maximum SoC that is NaN or infinite.
pub fn resolve_full_charge(
    settings: &BatterySettings,
    profile: Option<&dyn BatteryProfile>,
) -> Result<BatteryFullCharge, BatteryError> {
    let adjustment = &settings.adjustment;
    let mut interval_days = adjustment.full_charge_interval_days;
    let mut detect_percentage = adjustment.full_charge_detect_percentage;
    let mut soc_percentage = settings.full_charge_soc_percentage;
    if let Some(profile) = profile {
        if interval_days.is_none() {
            interval_days = profile.full_charge_interval_days();
        }
        if detect_percentage.is_none() {
            detect_percentage = Some(profile.full_charge_detect_percentage());
        }
        soc_percentage = eos_numeric::py::min(
            soc_percentage,
            py_floor(profile.technical_max_soc_percent())?,
        );
    }
    let detect_percentage =
        detect_percentage.unwrap_or(BATTERY_DEFAULT_FULL_CHARGE_DETECT_PERCENTAGE);
    Ok(BatteryFullCharge {
        interval_days,
        soc_percentage,
        detect_percentage: eos_numeric::py::min(detect_percentage, soc_percentage),
    })
}

/// `x or y` of an `Optional[float]`: `x` unless it is `None` or zero.
fn or_else(
    value: Option<f64>,
    fallback: impl FnOnce() -> Result<f64, BatteryError>,
) -> Result<f64, BatteryError> {
    match value {
        Some(value) if value != 0.0 => Ok(value),
        _ => fallback(),
    }
}

/// `resolve_battery_parameters`: all parameters for a profile and an operating point.
///
/// # Errors
///
/// `BatterySocRangeError` for an empty SoC range, `BatteryResolutionError` for limits that
/// cannot be converted to power.
pub fn resolve_battery_parameters(
    settings: &BatterySettings,
    profile: &Arc<dyn BatteryProfile>,
    capacity_wh: &Int,
    operating_point: &BatteryOperatingPoint,
) -> Result<BatteryOperatingParameters, BatteryError> {
    let temperature_degc = operating_point.temperature_degc;
    let soc_factor = operating_point.soc_factor;
    let soc_percent = soc_factor * 100.0;
    let adjustment = &settings.adjustment;
    let view: &dyn BatteryProfile = profile.as_ref();
    let as_resolution = |error: BatteryError| -> BatteryError {
        if error.is_value_error() {
            resolution_error(settings, error.message())
        } else {
            error
        }
    };

    let max_charge_power_w = match view
        .max_charge_crate(temperature_degc, soc_percent)
        .map_err(lookup_error)?
    {
        None => 0.0,
        Some(limit) => eos_numeric::py::max(
            0.0,
            limited_power_w(
                limit,
                view,
                capacity_wh,
                view.max_charge_power_w(),
                installation_cap_w(
                    view,
                    adjustment.max_charge_power_w,
                    view.max_charge_power_w(),
                    BATTERY_GENERIC_MAX_CHARGE_POWER_W,
                ),
            )
            .map_err(as_resolution)?,
        ),
    };

    let max_discharge_power_w = match view
        .max_discharge_crate(temperature_degc, soc_percent)
        .map_err(lookup_error)?
    {
        None => 0.0,
        Some(limit) => limited_power_w(
            limit,
            view,
            capacity_wh,
            view.max_discharge_power_w(),
            installation_cap_w(
                view,
                adjustment.max_discharge_power_w,
                view.max_discharge_power_w(),
                BATTERY_GENERIC_MAX_DISCHARGE_POWER_W,
            ),
        )
        .map_err(as_resolution)?,
    };

    let (charge_curve, discharge_curve) = device_efficiency_curves(settings, view, capacity_wh)?;
    let reference_wh = efficiency_capacity_wh(view, capacity_wh);
    let fixed = |efficiency: Option<f64>| efficiency.filter(|_| !view.scale_efficiency_curves());
    let charging_efficiency = or_else(fixed(adjustment.charge_efficiency), || {
        efficiency_at_power(
            charge_curve.as_deref().unwrap_or(view.charge_efficiency()),
            operating_point.charge_power_w,
            max_charge_power_w,
            &reference_wh,
        )
    })?;
    let discharging_efficiency = or_else(fixed(adjustment.discharge_efficiency), || {
        efficiency_at_power(
            discharge_curve
                .as_deref()
                .unwrap_or(view.discharge_efficiency()),
            operating_point.discharge_power_w,
            max_discharge_power_w,
            &reference_wh,
        )
    })?;

    let (min_soc, max_soc) = resolve_soc_range(settings, Some(view))?;

    Ok(BatteryOperatingParameters {
        temperature_degc,
        soc_factor,
        capacity_wh: capacity_wh.clone(),
        charging_efficiency,
        discharging_efficiency,
        max_charge_power_w,
        max_discharge_power_w,
        min_soc_percentage: min_soc,
        max_soc_percentage: max_soc,
        profile: Some(Arc::clone(profile)),
    })
}

/// `resolve_battery_parameters_without_profile`: the profile adjustment and the former
/// defaults, with a description of each default used.
#[must_use]
pub fn resolve_battery_parameters_without_profile(
    settings: &BatterySettings,
    operating_point: &BatteryOperatingPoint,
) -> (BatteryOperatingParameters, Vec<String>) {
    let adjustment = &settings.adjustment;
    let mut defaults: Vec<String> = Vec::new();
    let capacity_wh = adjustment.nominal_capacity_wh.clone().unwrap_or_else(|| {
        defaults.push(format!(
            "nominal capacity {BATTERY_FALLBACK_CAPACITY_WH} Wh"
        ));
        Int::Small(BATTERY_FALLBACK_CAPACITY_WH)
    });
    let max_charge_power_w = adjustment.max_charge_power_w.unwrap_or_else(|| {
        defaults.push(format!(
            "maximum charge power {} W",
            float_str(BATTERY_FALLBACK_MAX_CHARGE_POWER_W)
        ));
        BATTERY_FALLBACK_MAX_CHARGE_POWER_W
    });
    let max_discharge_power_w = adjustment.max_discharge_power_w.unwrap_or_else(|| {
        defaults.push(format!(
            "maximum discharge power {} W",
            float_str(BATTERY_FALLBACK_MAX_DISCHARGE_POWER_W)
        ));
        BATTERY_FALLBACK_MAX_DISCHARGE_POWER_W
    });
    if adjustment.charge_efficiency.is_none() {
        defaults.push(format!(
            "charging efficiency {}",
            float_str(BATTERY_FALLBACK_CHARGING_EFFICIENCY)
        ));
    }
    if adjustment.discharge_efficiency.is_none() {
        defaults.push(format!(
            "discharging efficiency {}",
            float_str(BATTERY_FALLBACK_DISCHARGING_EFFICIENCY)
        ));
    }
    defaults.push("no SoC dependent power limits".into());
    let or = |value: Option<f64>, fallback: f64| match value {
        Some(value) if value != 0.0 => value,
        _ => fallback,
    };
    (
        BatteryOperatingParameters {
            temperature_degc: operating_point.temperature_degc,
            soc_factor: operating_point.soc_factor,
            capacity_wh,
            charging_efficiency: or(
                adjustment.charge_efficiency,
                BATTERY_FALLBACK_CHARGING_EFFICIENCY,
            ),
            discharging_efficiency: or(
                adjustment.discharge_efficiency,
                BATTERY_FALLBACK_DISCHARGING_EFFICIENCY,
            ),
            max_charge_power_w,
            max_discharge_power_w,
            min_soc_percentage: settings.min_soc_percentage,
            max_soc_percentage: settings.max_soc_percentage,
            profile: None,
        },
        defaults,
    )
}

// ---------------------------------------------------------------------------
// Power curves for simulations
// ---------------------------------------------------------------------------

/// Which limit of the profile a table reads.
#[derive(Clone, Copy)]
enum Direction {
    Charge,
    Discharge,
}

/// `_power_limit_table_w`: the power limit \[W\] per SoC percent at one temperature.
fn power_limit_table_w(
    direction: Direction,
    temperature_degc: f64,
    profile: &dyn BatteryProfile,
    capacity_wh: &Int,
    profile_cap_w: Option<f64>,
    installation_cap_w: Option<f64>,
) -> Result<Vec<f64>, BatteryError> {
    let mut table: Vec<f64> = Vec::with_capacity(101);
    for soc_percent in 0..BATTERY_SOC_TABLE_POINTS {
        let soc = soc_percent as f64;
        let limit = match direction {
            Direction::Charge => profile.max_charge_crate(temperature_degc, soc),
            Direction::Discharge => profile.max_discharge_crate(temperature_degc, soc),
        };
        let Some(limit) = limit.map_err(lookup_error)? else {
            table.push(0.0);
            continue;
        };
        let power_w = limited_power_w(
            limit,
            profile,
            capacity_wh,
            profile_cap_w,
            installation_cap_w,
        )?;
        table.push(eos_numeric::py::max(power_w, 0.0));
    }
    Ok(table)
}

/// `max(list)` of floats: the first of the largest, a NaN never compared larger.
fn py_max_list(values: &[f64]) -> f64 {
    values
        .iter()
        .copied()
        .reduce(eos_numeric::py::max)
        .unwrap_or(f64::NAN)
}

/// `profile_peak_power_w`: the highest charge and discharge power of the profile over SoC,
/// without installation limit.
///
/// # Errors
///
/// `ValueError` for limits that cannot be converted to power.
pub fn profile_peak_power_w(
    profile: &dyn BatteryProfile,
    capacity_wh: &Int,
    temperature_degc: f64,
) -> Result<(f64, f64), BatteryError> {
    let charge = power_limit_table_w(
        Direction::Charge,
        temperature_degc,
        profile,
        capacity_wh,
        profile.max_charge_power_w(),
        None,
    )?;
    let discharge = power_limit_table_w(
        Direction::Discharge,
        temperature_degc,
        profile,
        capacity_wh,
        profile.max_discharge_power_w(),
        None,
    )?;
    Ok((py_max_list(&charge), py_max_list(&discharge)))
}

/// `_efficiency_curve`: an efficiency curve sampled over the power fraction of `max_power_w`.
fn efficiency_curve(
    efficiencies: &dyn Curve,
    max_power_w: f64,
    capacity_wh: &Int,
    fractions: &[f64],
) -> Result<Option<Vec<(f64, f64)>>, BatteryError> {
    if max_power_w <= 0.0 {
        return Ok(None);
    }
    let mut curve: Vec<(f64, f64)> = Vec::new();
    for &fraction in fractions {
        let c_rate = true_div(fraction * max_power_w, capacity_wh)?;
        let Some(efficiency) = efficiencies.lookup(c_rate).map_err(lookup_error)? else {
            return Ok(None);
        };
        curve.push((fraction, efficiency));
    }
    Ok(Some(curve))
}

/// `resolve_battery_power_curves`: the profile over the whole SoC range at one temperature,
/// capped like `resolve_battery_parameters`. A direction the profile inhibits at this
/// temperature has a table of zeros and no efficiency curve.
///
/// # Errors
///
/// `ValueError` for limits that cannot be converted to power.
pub fn resolve_battery_power_curves(
    settings: &BatterySettings,
    profile: &dyn BatteryProfile,
    capacity_wh: &Int,
    temperature_degc: f64,
) -> Result<BatteryPowerCurves, BatteryError> {
    let adjustment = &settings.adjustment;
    let charge_table = power_limit_table_w(
        Direction::Charge,
        temperature_degc,
        profile,
        capacity_wh,
        profile.max_charge_power_w(),
        installation_cap_w(
            profile,
            adjustment.max_charge_power_w,
            profile.max_charge_power_w(),
            BATTERY_GENERIC_MAX_CHARGE_POWER_W,
        ),
    )?;
    let max_charge_power_w = py_max_list(&charge_table);
    let discharge_table = power_limit_table_w(
        Direction::Discharge,
        temperature_degc,
        profile,
        capacity_wh,
        profile.max_discharge_power_w(),
        installation_cap_w(
            profile,
            adjustment.max_discharge_power_w,
            profile.max_discharge_power_w(),
            BATTERY_GENERIC_MAX_DISCHARGE_POWER_W,
        ),
    )?;
    let max_discharge_power_w = py_max_list(&discharge_table);
    let reference_wh = efficiency_capacity_wh(profile, capacity_wh);
    let (charge_curve, discharge_curve) = device_efficiency_curves(settings, profile, capacity_wh)?;
    // The losses of an AC charger change sharply at low power: such a profile is sampled on
    // the 1 % grid of the storage kernel.
    let fractions = if profile.efficiency_reference_capacity_wh().is_some() {
        (0..101).map(|i| f64::from(i) / 100.0).collect()
    } else {
        battery_efficiency_curve_fractions()
    };
    Ok(BatteryPowerCurves {
        temperature_degc,
        charging_efficiency_curve: efficiency_curve(
            charge_curve
                .as_deref()
                .unwrap_or(profile.charge_efficiency()),
            max_charge_power_w,
            &reference_wh,
            &fractions,
        )?,
        discharging_efficiency_curve: efficiency_curve(
            discharge_curve
                .as_deref()
                .unwrap_or(profile.discharge_efficiency()),
            max_discharge_power_w,
            &reference_wh,
            &fractions,
        )?,
        charge_power_limit_w_by_soc: charge_table,
        discharge_power_limit_w_by_soc: discharge_table,
        max_charge_power_w,
        max_discharge_power_w,
    })
}

impl eos_numeric::PyException for BatteryError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Resolution(_) => "BatteryResolutionError",
            Self::SocRange(_) => "BatterySocRangeError",
            Self::Value(_) => "ValueError",
            Self::Other { class, .. } => crate::common::static_class(class),
        }
    }
}
