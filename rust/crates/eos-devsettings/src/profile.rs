//! What the settings read of the device profiles (`devices/profile/`, the package
//! `eos-profile`): the compiled battery and inverter profiles, their curves, and the
//! profile store.
//!
//! WAITING FOR `eos-profile`: the compiled profiles (`batteryprofileruntime.py:BatteryProfile`,
//! `inverterprofile.py:InverterProfile`), their curves (`profilecurve.py:PrecomputedCurve`)
//! and the store (`profilestore.py:get_profile_store`, which reads the global configuration
//! for its folders) belong to another package of the port. The settings read them through
//! these traits; `eos-profile` implements them. Every method names the attribute of the
//! reference it stands for.

use std::sync::Arc;

/// `profilecurve.py:PrecomputedCurve` as the settings read it: breakpoints, values, lookup.
pub trait Curve: Send + Sync {
    /// `curve.x`: the strictly increasing breakpoints.
    fn x(&self) -> &[f64];
    /// `curve.y`: the values at the breakpoints.
    fn y(&self) -> &[f64];
    /// `curve.lookup(query)`: the value at `query`, `None` where the curve rejects it.
    fn lookup(&self, query: f64) -> Option<f64>;
}

/// `PrecomputedCurve.from_points(x, y)` with the default interpolation (linear) and
/// out-of-range behaviour (clamp to the nearest breakpoint).
pub trait CurveFactory: Send + Sync {
    /// Builds the curve.
    ///
    /// # Errors
    ///
    /// The `ValueError` message of `from_points` for invalid points (fewer than two, not
    /// strictly increasing, lengths differ).
    fn curve_from_points(&self, x: &[f64], y: &[f64]) -> Result<Arc<dyn Curve>, String>;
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
    /// `max_charge_crate(temperature_degC, soc_percent)`: the charge limit in the limit
    /// unit, `None` where charging is inhibited.
    fn max_charge_crate(&self, temperature_degc: f64, soc_percent: f64) -> Option<f64>;
    /// `max_discharge_crate(temperature_degC, soc_percent)`.
    fn max_discharge_crate(&self, temperature_degc: f64, soc_percent: f64) -> Option<f64>;
    /// `charge_efficiency`: the curve over the absolute C-rate (`c_rate` is `x`,
    /// `efficiency` is `y`).
    fn charge_efficiency(&self) -> &dyn Curve;
    /// `discharge_efficiency`.
    fn discharge_efficiency(&self) -> &dyn Curve;
    /// `charge_efficiency_at(c_rate)`: `charge_efficiency.lookup(abs(c_rate))`.
    fn charge_efficiency_at(&self, c_rate: f64) -> Option<f64> {
        self.charge_efficiency().lookup(c_rate.abs())
    }
    /// `discharge_efficiency_at(c_rate)`.
    fn discharge_efficiency_at(&self, c_rate: f64) -> Option<f64> {
        self.discharge_efficiency().lookup(c_rate.abs())
    }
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
}

/// `inverterprofile.py:_curve_value`: the value of a curve, a `ValueError` where it has none.
///
/// # Errors
///
/// `ValueError("Curve has no value at {query}.")`.
pub fn curve_value(curve: &dyn Curve, query: f64) -> Result<f64, String> {
    curve.lookup(query).ok_or_else(|| {
        format!(
            "Curve has no value at {}.",
            eos_pvlib::pystr::float_repr(query)
        )
    })
}

impl InverterProfile {
    /// `dc_to_ac_efficiency_at(load_fraction)`.
    ///
    /// # Errors
    ///
    /// The `ValueError` of [`curve_value`].
    pub fn dc_to_ac_efficiency_at(&self, load_fraction: f64) -> Result<f64, String> {
        curve_value(self.dc_to_ac_efficiency.as_ref(), load_fraction)
    }

    /// `ac_to_dc_efficiency_at(load_fraction)`.
    ///
    /// # Errors
    ///
    /// The `ValueError` of [`curve_value`].
    pub fn ac_to_dc_efficiency_at(&self, load_fraction: f64) -> Result<f64, String> {
        curve_value(self.ac_to_dc_efficiency.as_ref(), load_fraction)
    }

    /// `power_fraction_at(temperature_degC)`: 1.0 without a derating curve.
    ///
    /// # Errors
    ///
    /// The `ValueError` of [`curve_value`].
    pub fn power_fraction_at(&self, temperature_degc: f64) -> Result<f64, String> {
        match &self.power_derating {
            None => Ok(1.0),
            Some(curve) => curve_value(curve.as_ref(), temperature_degc),
        }
    }
}

/// An exception of the profile store: `FileNotFoundError` for a missing profile,
/// `ValueError` for an invalid one, `OSError` for one that cannot be read, or another
/// class the store raises (`RuntimeError` of `get_config()` before the configuration).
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
