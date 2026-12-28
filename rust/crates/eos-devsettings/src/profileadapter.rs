//! The types of `eos-profile` behind the traits of [`crate::profile`]: its curves, its
//! compiled battery and inverter profiles, its store, and its errors.
//!
//! The settings keep reading the profiles through the traits, because the reference reads
//! them by duck typing: the store is `get_profile_store()`, which needs the global
//! configuration for its folders, and the recorded cases hand the settings stub stores and
//! stub limit maps. Here the compiled objects of `eos-profile` implement those traits, so a
//! caller hands the settings an [`EosProfileStore`] over a real
//! [`eos_profile::profilestore::ProfileStore`].
//!
//! Where the two crates disagree:
//!
//! - `eos_profile::Error` is an enum with a `&'static str` class, pydantic's errors and a
//!   state outside parity (`Undefined`); [`ProfileError`] is the class and `str()` the
//!   settings test with `except`. [`profile_error`] keeps the raised class of a validator
//!   (which `PyException::class_name` of `eos-profile` folds into `Exception`) and gives
//!   `Undefined` the class `Undefined`, which no `except` of the settings catches.
//! - The inverter profile of `eos-profile` holds concrete curves; the settings replace them
//!   with curves of the adjustment (`dataclasses.replace`) and the recorded cases with stub
//!   curves, so [`inverter_profile`] puts each curve behind an `Arc<dyn Curve>`.
//! - `ProfileStore::get` takes the document type and options and returns the shared
//!   `Arc<Compiled>`; a compiled battery profile cannot be borrowed out of that `Arc` as a
//!   trait object without a check of the variant at every call, so [`EosProfileStore`]
//!   clones the profile out of it (the settings never compare profiles by identity).

use std::sync::Arc;

use eos_profile::batteryprofileruntime::{self, PrecomputedEfficiencyCurve};
use eos_profile::inverterprofile;
use eos_profile::profilecurve::{CurveInterpolation, OutOfRangeBehavior, PrecomputedCurve};
use eos_profile::profilestore::{Compiled, DocumentType, ProfileStore};
use eos_pydantic::value::Int;

use crate::profile::{
    BatteryProfile, BatteryProfileStore, Curve, CurveFactory, InverterProfile,
    InverterProfileStore, ProfileError,
};

/// The class `Undefined` of a state the reference does not define (see
/// [`eos_profile::Error::Undefined`]).
pub const UNDEFINED_CLASS: &str = "Undefined";

/// An error of `eos-profile` as the class and `str()` the settings read.
///
/// A Python exception keeps its class; a `ValidationError` of pydantic is `ValidationError`;
/// an exception a validator raised keeps the class it was raised with; a state outside
/// parity is [`UNDEFINED_CLASS`] with its description.
#[must_use]
pub fn profile_error(error: eos_profile::Error) -> ProfileError {
    match error {
        eos_profile::Error::Py { class, message } => ProfileError {
            class: class.to_owned(),
            message,
        },
        eos_profile::Error::Model(eos_pydantic::model::Error::Raised(raised)) => ProfileError {
            class: raised.class,
            message: raised.message,
        },
        eos_profile::Error::Model(eos_pydantic::model::Error::Validation(validation)) => {
            ProfileError {
                class: "ValidationError".to_owned(),
                message: validation.to_string(),
            }
        }
        eos_profile::Error::Undefined(message) => ProfileError {
            class: UNDEFINED_CLASS.to_owned(),
            message,
        },
    }
}

impl From<eos_profile::Error> for ProfileError {
    fn from(error: eos_profile::Error) -> Self {
        profile_error(error)
    }
}

impl Curve for PrecomputedCurve {
    fn x(&self) -> &[f64] {
        &self.x
    }

    fn y(&self) -> &[f64] {
        &self.y
    }

    fn lookup(&self, query: f64) -> Result<Option<f64>, ProfileError> {
        Self::lookup(self, query).map_err(profile_error)
    }

    fn with_efficiency_at(
        &self,
        reference: f64,
        efficiency: f64,
    ) -> Result<Arc<dyn Curve>, ProfileError> {
        let curve = Self::with_efficiency_at(self, reference, efficiency)?;
        Ok(Arc::new(curve))
    }
}

/// `c_rate` is `x`, `efficiency` is `y`.
impl Curve for PrecomputedEfficiencyCurve {
    fn x(&self) -> &[f64] {
        self.c_rate()
    }

    fn y(&self) -> &[f64] {
        self.efficiency()
    }

    fn lookup(&self, query: f64) -> Result<Option<f64>, ProfileError> {
        Self::lookup(self, query).map_err(profile_error)
    }

    fn with_efficiency_at(
        &self,
        reference: f64,
        efficiency: f64,
    ) -> Result<Arc<dyn Curve>, ProfileError> {
        let curve = PrecomputedCurve::with_efficiency_at(&self.0, reference, efficiency)?;
        Ok(Arc::new(curve))
    }
}

impl BatteryProfile for batteryprofileruntime::BatteryProfile {
    fn battery_model(&self) -> &str {
        &self.battery_model
    }

    fn limit_unit(&self) -> &str {
        &self.limit_unit
    }

    fn nominal_voltage_v(&self) -> Option<f64> {
        self.nominal_voltage_v
    }

    fn nominal_capacity_wh(&self) -> Option<f64> {
        self.nominal_capacity_wh
    }

    fn max_charge_power_w(&self) -> Option<f64> {
        self.max_charge_power_w
    }

    fn max_discharge_power_w(&self) -> Option<f64> {
        self.max_discharge_power_w
    }

    fn technical_min_soc_percent(&self) -> f64 {
        self.technical_min_soc_percent
    }

    fn technical_max_soc_percent(&self) -> f64 {
        self.technical_max_soc_percent
    }

    fn full_charge_interval_days(&self) -> Option<f64> {
        self.full_charge_interval_days
    }

    fn full_charge_detect_percentage(&self) -> i64 {
        self.full_charge_detect_percentage
    }

    fn efficiency_reference_capacity_wh(&self) -> Option<Int> {
        self.efficiency_reference_capacity_wh.clone()
    }

    fn scale_efficiency_curves(&self) -> bool {
        self.scale_efficiency_curves
    }

    fn max_charge_crate(
        &self,
        temperature_degc: f64,
        soc_percent: f64,
    ) -> Result<Option<f64>, ProfileError> {
        Self::max_charge_crate(self, temperature_degc, soc_percent).map_err(profile_error)
    }

    fn max_discharge_crate(
        &self,
        temperature_degc: f64,
        soc_percent: f64,
    ) -> Result<Option<f64>, ProfileError> {
        Self::max_discharge_crate(self, temperature_degc, soc_percent).map_err(profile_error)
    }

    fn charge_efficiency(&self) -> &dyn Curve {
        &self.charge_efficiency
    }

    fn discharge_efficiency(&self) -> &dyn Curve {
        &self.discharge_efficiency
    }
}

/// `PrecomputedCurve.from_points(x, y)` of `eos-profile` with the defaults of the reference:
/// linear interpolation, clamped to the nearest breakpoint.
#[derive(Debug, Clone, Copy, Default)]
pub struct PrecomputedCurveFactory;

impl CurveFactory for PrecomputedCurveFactory {
    fn curve_from_points(&self, x: &[f64], y: &[f64]) -> Result<Arc<dyn Curve>, ProfileError> {
        let curve = PrecomputedCurve::from_points(
            x,
            y,
            CurveInterpolation::Linear,
            OutOfRangeBehavior::ClampToNearest,
        )?;
        Ok(Arc::new(curve))
    }
}

/// The compiled inverter profile of `eos-profile` with its curves behind `Arc<dyn Curve>`.
#[must_use]
pub fn inverter_profile(profile: inverterprofile::InverterProfile) -> InverterProfile {
    InverterProfile {
        inverter_model: profile.inverter_model,
        nominal_power_w: profile.nominal_power_w,
        max_ac_charge_power_w: profile.max_ac_charge_power_w,
        ac_charge_limits_total_charge: profile.ac_charge_limits_total_charge,
        dc_to_ac_efficiency: Arc::new(profile.dc_to_ac_efficiency),
        ac_to_dc_efficiency: Arc::new(profile.ac_to_dc_efficiency),
        power_derating: profile
            .power_derating
            .map(|curve| Arc::new(curve) as Arc<dyn Curve>),
        standby_power_w: profile.standby_power_w,
        scale_efficiency_curves: profile.scale_efficiency_curves,
    }
}

impl From<inverterprofile::InverterProfile> for InverterProfile {
    fn from(profile: inverterprofile::InverterProfile) -> Self {
        inverter_profile(profile)
    }
}

/// `get_profile_store()` as the settings read it: a store of `eos-profile` over the folders
/// of the configuration (`general.data_folder_path`, `package_root_path`), which the caller
/// reads.
#[derive(Clone)]
pub struct EosProfileStore {
    store: Arc<ProfileStore>,
    curves: PrecomputedCurveFactory,
}

impl EosProfileStore {
    /// The settings' view of `store`.
    #[must_use]
    pub fn new(store: Arc<ProfileStore>) -> Self {
        Self {
            store,
            curves: PrecomputedCurveFactory,
        }
    }

    /// The store of `eos-profile`.
    #[must_use]
    pub fn store(&self) -> &Arc<ProfileStore> {
        &self.store
    }
}

/// The error of a compiled profile of the other type: `ProfileStore.get` returns what the
/// compile function of the document type returns, so no store reaches it.
fn other_type(expected: &str, name: &str) -> ProfileError {
    ProfileError {
        class: UNDEFINED_CLASS.to_owned(),
        message: format!("The profile store returned no {expected} profile for '{name}'."),
    }
}

impl BatteryProfileStore for EosProfileStore {
    fn get(&self, name: &str) -> Result<Arc<dyn BatteryProfile>, ProfileError> {
        match self.store.get(DocumentType::Battery, name, &[])?.as_ref() {
            Compiled::Battery(profile) => Ok(Arc::new(profile.clone())),
            Compiled::Inverter(_) => Err(other_type("battery", name)),
        }
    }
}

impl InverterProfileStore for EosProfileStore {
    fn get(&self, name: &str) -> Result<Arc<InverterProfile>, ProfileError> {
        match self.store.get(DocumentType::Inverter, name, &[])?.as_ref() {
            Compiled::Inverter(profile) => Ok(Arc::new(inverter_profile(profile.clone()))),
            Compiled::Battery(_) => Err(other_type("inverter", name)),
        }
    }

    fn curves(&self) -> &dyn CurveFactory {
        &self.curves
    }
}
