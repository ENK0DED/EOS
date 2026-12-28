//! What the settings read of the device profiles (`devices/profile/`, the package
//! `eos-profile`): the compiled battery and inverter profiles, their curves, and the
//! profile store.
//!
//! The settings read the compiled profiles (`batteryprofileruntime.py:BatteryProfile`,
//! `inverterprofile.py:InverterProfile`), their curves (`profilecurve.py:PrecomputedCurve`)
//! and the store (`profilestore.py:get_profile_store`) through these traits, as the reference
//! reads them by duck typing: the store needs the global configuration for its folders, and
//! the recorded cases hand the settings stub stores and stub limit maps. The types of
//! `eos-profile` implement them in [`crate::profileadapter`]. Every method names the
//! attribute of the reference it stands for.

use std::sync::Arc;

use eos_pydantic::value::Int;

/// `profilecurve.py:PrecomputedCurve` as the settings read it: breakpoints, values, lookup.
pub trait Curve: Send + Sync {
    /// `curve.x`: the strictly increasing breakpoints.
    fn x(&self) -> &[f64];
    /// `curve.y`: the values at the breakpoints.
    fn y(&self) -> &[f64];
    /// `curve.lookup(query)`: the value at `query`, `None` where the curve rejects it.
    ///
    /// # Errors
    ///
    /// The exception of the lookup: `IndexError("tuple index out of range")` where the
    /// reference reads past its segments (a NaN query of a linear curve).
    fn lookup(&self, query: f64) -> Result<Option<f64>, ProfileError>;
    /// `curve.with_efficiency_at(reference, efficiency)`: the curve with its losses scaled so
    /// that it has the efficiency at the reference point.
    ///
    /// # Errors
    ///
    /// The `ValueError` of the scaling.
    fn with_efficiency_at(
        &self,
        reference: f64,
        efficiency: f64,
    ) -> Result<Arc<dyn Curve>, ProfileError>;
}

/// `PrecomputedCurve.from_points(x, y)` with the default interpolation (linear) and
/// out-of-range behaviour (clamp to the nearest breakpoint).
pub trait CurveFactory: Send + Sync {
    /// Builds the curve.
    ///
    /// # Errors
    ///
    /// The `ValueError` of `from_points` for invalid points (fewer than two, not strictly
    /// increasing, lengths differ).
    fn curve_from_points(&self, x: &[f64], y: &[f64]) -> Result<Arc<dyn Curve>, ProfileError>;
}

/// `batteryprofileruntime.py:BatteryProfile`: the attributes and lookups the battery
/// resolution reads.
pub trait BatteryProfile: Send + Sync {
    /// `battery_model`.
    fn battery_model(&self) -> &str;
    /// `limit_unit`: `C-rate`, `W` or `A`.
    fn limit_unit(&self) -> &str;
    /// `nominal_voltage_v`.
    fn nominal_voltage_v(&self) -> Option<f64>;
    /// `nominal_capacity_wh`, `None` for a generic profile.
    fn nominal_capacity_wh(&self) -> Option<f64>;
    /// `max_charge_power_w`: the absolute charge power limit of the model.
    fn max_charge_power_w(&self) -> Option<f64>;
    /// `max_discharge_power_w`.
    fn max_discharge_power_w(&self) -> Option<f64>;
    /// `technical_min_soc_percent`.
    fn technical_min_soc_percent(&self) -> f64;
    /// `technical_max_soc_percent`.
    fn technical_max_soc_percent(&self) -> f64;
    /// `full_charge_interval_days`.
    fn full_charge_interval_days(&self) -> Option<f64>;
    /// `full_charge_detect_percentage`.
    fn full_charge_detect_percentage(&self) -> i64;
    /// `efficiency_reference_capacity_wh`: the fixed capacity the C-rates of the efficiency
    /// curves refer to, `None` for the installed one.
    fn efficiency_reference_capacity_wh(&self) -> Option<Int>;
    /// `scale_efficiency_curves`: a single efficiency of the adjustment scales the curve
    /// instead of replacing it.
    fn scale_efficiency_curves(&self) -> bool;
    /// `max_charge_crate(temperature_degC, soc_percent)`: the charge limit in the limit
    /// unit, `None` where charging is inhibited.
    ///
    /// # Errors
    ///
    /// The exception of the limit map: the `ValueError` or `OverflowError` of rounding a
    /// NaN or infinite SoC within the temperature range, the `IndexError` of an index
    /// outside the map.
    fn max_charge_crate(
        &self,
        temperature_degc: f64,
        soc_percent: f64,
    ) -> Result<Option<f64>, ProfileError>;
    /// `max_discharge_crate(temperature_degC, soc_percent)`.
    ///
    /// # Errors
    ///
    /// As [`BatteryProfile::max_charge_crate`].
    fn max_discharge_crate(
        &self,
        temperature_degc: f64,
        soc_percent: f64,
    ) -> Result<Option<f64>, ProfileError>;
    /// `charge_efficiency`: the curve over the absolute C-rate (`c_rate` is `x`,
    /// `efficiency` is `y`).
    fn charge_efficiency(&self) -> &dyn Curve;
    /// `discharge_efficiency`.
    fn discharge_efficiency(&self) -> &dyn Curve;
}

/// `inverterprofile.py:InverterProfile` with the curves the adjustment may replace
/// (`dataclasses.replace(profile, ...)` in `inverterresolution.py`).
#[derive(Clone)]
pub struct InverterProfile {
    /// `inverter_model`.
    pub inverter_model: String,
    /// `nominal_power_w`, `None` for a generic profile.
    pub nominal_power_w: Option<f64>,
    /// `max_ac_charge_power_w`.
    pub max_ac_charge_power_w: Option<f64>,
    /// `ac_charge_limits_total_charge`.
    pub ac_charge_limits_total_charge: bool,
    /// `dc_to_ac_efficiency`: over the load fraction of the nominal power.
    pub dc_to_ac_efficiency: Arc<dyn Curve>,
    /// `ac_to_dc_efficiency`.
    pub ac_to_dc_efficiency: Arc<dyn Curve>,
    /// `power_derating`: the allowed fraction of the nominal power over the ambient
    /// temperature, `None` without derating.
    pub power_derating: Option<Arc<dyn Curve>>,
    /// `standby_power_w`: the AC input while idle without PV generation \[W\].
    pub standby_power_w: f64,
    /// `scale_efficiency_curves`: a single efficiency of the adjustment scales the curve
    /// instead of replacing it.
    pub scale_efficiency_curves: bool,
}

/// `inverterprofile.py:_curve_value`: the value of a curve, a `ValueError` where it has none.
///
/// # Errors
///
/// `ValueError("Curve has no value at {query}.")`, or the exception of [`Curve::lookup`].
pub fn curve_value(curve: &dyn Curve, query: f64) -> Result<f64, ProfileError> {
    curve.lookup(query)?.ok_or_else(|| ProfileError {
        class: "ValueError".into(),
        message: format!(
            "Curve has no value at {}.",
            eos_pvlib::pystr::float_repr(query)
        ),
    })
}

impl InverterProfile {
    /// `dc_to_ac_efficiency_at(load_fraction)`.
    ///
    /// # Errors
    ///
    /// The exception of [`curve_value`].
    pub fn dc_to_ac_efficiency_at(&self, load_fraction: f64) -> Result<f64, ProfileError> {
        curve_value(self.dc_to_ac_efficiency.as_ref(), load_fraction)
    }

    /// `ac_to_dc_efficiency_at(load_fraction)`.
    ///
    /// # Errors
    ///
    /// The exception of [`curve_value`].
    pub fn ac_to_dc_efficiency_at(&self, load_fraction: f64) -> Result<f64, ProfileError> {
        curve_value(self.ac_to_dc_efficiency.as_ref(), load_fraction)
    }

    /// `power_fraction_at(temperature_degC)`: 1.0 without a derating curve.
    ///
    /// # Errors
    ///
    /// The exception of [`curve_value`].
    pub fn power_fraction_at(&self, temperature_degc: f64) -> Result<f64, ProfileError> {
        match &self.power_derating {
            None => Ok(1.0),
            Some(curve) => curve_value(curve.as_ref(), temperature_degc),
        }
    }
}

/// An exception of the profiles: of the store (`FileNotFoundError` for a missing profile,
/// `ValueError` for an invalid one, `OSError` for one that cannot be read, or another
/// class the store raises, `RuntimeError` of `get_config()` before the configuration), or
/// of a lookup (`IndexError`, the `ValueError` or `OverflowError` of a rounding).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileError {
    /// The class name.
    pub class: String,
    /// `str(exception)`.
    pub message: String,
}

/// `OSError` and its built-in subclasses (those `eos-profile`'s `pyos.rs` raises by `errno`,
/// and `ConnectionError`), with `io.UnsupportedOperation`, which is both an `OSError` and a
/// `ValueError`.
pub const OS_ERROR_CLASSES: [&str; 17] = [
    "OSError",
    "BlockingIOError",
    "ChildProcessError",
    "ConnectionError",
    "BrokenPipeError",
    "ConnectionAbortedError",
    "ConnectionRefusedError",
    "ConnectionResetError",
    "FileExistsError",
    "FileNotFoundError",
    "InterruptedError",
    "IsADirectoryError",
    "NotADirectoryError",
    "PermissionError",
    "ProcessLookupError",
    "TimeoutError",
    "UnsupportedOperation",
];

/// `ValueError` and the subclasses a profile store can raise: the built-in `UnicodeError`
/// family, `json.JSONDecodeError`, pydantic's `ValidationError` and
/// `PydanticSerializationError`, `io.UnsupportedOperation`, and the resolution errors of the
/// settings.
pub const VALUE_ERROR_CLASSES: [&str; 12] = [
    "ValueError",
    "UnicodeError",
    "UnicodeDecodeError",
    "UnicodeEncodeError",
    "UnicodeTranslateError",
    "JSONDecodeError",
    "ValidationError",
    "PydanticSerializationError",
    "UnsupportedOperation",
    "BatteryResolutionError",
    "BatterySocRangeError",
    "InverterResolutionError",
];

impl ProfileError {
    /// Whether `except OSError` catches the error.
    #[must_use]
    pub fn is_os_error(&self) -> bool {
        OS_ERROR_CLASSES.contains(&self.class.as_str())
    }

    /// Whether `except ValueError` catches the error.
    #[must_use]
    pub fn is_value_error(&self) -> bool {
        VALUE_ERROR_CLASSES.contains(&self.class.as_str())
    }

    /// Whether `except (OSError, ValueError)` catches the error.
    #[must_use]
    pub fn is_os_or_value_error(&self) -> bool {
        self.is_os_error() || self.is_value_error()
    }
}

/// `get_profile_store().get(BatteryProfileSettings, name)`.
pub trait BatteryProfileStore: Send + Sync {
    /// The compiled battery profile of the given name.
    ///
    /// # Errors
    ///
    /// The exception of the store.
    fn get(&self, name: &str) -> Result<Arc<dyn BatteryProfile>, ProfileError>;
}

/// `get_profile_store().get(InverterProfileSettings, name)`.
pub trait InverterProfileStore: Send + Sync {
    /// The compiled inverter profile of the given name.
    ///
    /// # Errors
    ///
    /// The exception of the store.
    fn get(&self, name: &str) -> Result<Arc<InverterProfile>, ProfileError>;
    /// The curves the inverter resolution builds from the profile adjustment.
    fn curves(&self) -> &dyn CurveFactory;
}

/// `BatteryProfileSettings.profile_kind`.
pub const BATTERY_PROFILE_KIND: &str = "battery";

/// `InverterProfileSettings.profile_kind`.
pub const INVERTER_PROFILE_KIND: &str = "inverter";
