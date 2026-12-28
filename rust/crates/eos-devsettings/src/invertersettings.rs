//! `devices/settings/invertersettings.py`: the inverter settings, their validator and the
//! methods that resolve them.
//!
//! The profile store and the measurements are arguments: [`inverter_common_settings`]
//! takes the store its computed fields read, [`InverterDevice`] the store of the methods.

use std::sync::Arc;

use eos_models::inverter::InverterParams;
use eos_pydantic::model::model_construct;
use eos_pydantic::schema::{Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::{ModelInstance, PyErrorValue, Value};

use crate::common::{ClassRegistry, after, field, settings_base, str_dict};
use crate::devicebasesettings::devices_base_settings_builder;
use crate::devicemeasurement::MeasurementSource;
use crate::devicesabc::validate_efficiency_curve;
use crate::invertermeasurement::measure_operating_point;
use crate::inverterresolution::{
    INVERTER_FALLBACK_NOMINAL_POWER_G, INVERTER_FALLBACK_NOMINAL_POWER_W, InverterError,
    InverterOperatingParameters, InverterOperatingPoint, InverterSettings,
    check_inverter_adjustment, resolve_inverter_parameters,
    resolve_inverter_parameters_without_profile, resolve_nominal_power_w,
};
use crate::profile::{INVERTER_PROFILE_KIND, InverterProfile, InverterProfileStore, ProfileError};

const MODULE: &str = "devices.settings.invertersettings";

/// `INVERTER_DEFAULT_PROFILE`: the inverter profile used when the user selects none.
pub const INVERTER_DEFAULT_PROFILE: &str = "generic-hybrid";

/// `invertersettings.py:InverterProfileAdjustment`.
#[must_use]
pub fn inverter_profile_adjustment() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_inverter_profile_adjustment))
}

/// Declares the class of [`inverter_profile_adjustment`], once per process.
fn build_inverter_profile_adjustment() -> Arc<ModelClass> {
    settings_base("InverterProfileAdjustment")
        .field("nominal_power_w", Type::optional(Type::Float), Field::default(Value::None).gt(0).allow_inf_nan(false).json_schema_extra(str_dict(vec![("description", Value::from("Nominal AC power of the installed inverter [W]. Replaces the nominal power of the inverter profile. Required if the profile is generic and provides no nominal power. The effective value is available as 'effective_nominal_power_w'.")), ("examples", Value::List(vec![Value::None, Value::from(10000)]))])))
        .field("max_power_w", Type::optional(Type::Float), Field::default(Value::None).gt(0).allow_inf_nan(false).json_schema_extra(str_dict(vec![("description", Value::from("Maximum AC power of the installation [W], e.g. a configured output limit. Can only lower the (derated) nominal power. The effective value is available as 'effective_max_power_w'.")), ("examples", Value::List(vec![Value::None, Value::from(8000)]))])))
        .field("max_ac_charge_power_w", Type::optional(Type::Float), Field::default(Value::None).ge(0).allow_inf_nan(false).json_schema_extra(str_dict(vec![("description", Value::from("AC charge power limit of the installation [W]. Can only lower the limit of the inverter profile. 0 disables AC charging. The effective value is available as 'effective_max_ac_charge_power_w'.")), ("examples", Value::List(vec![Value::None, Value::from(0), Value::from(5000)]))])))
        .field("ac_to_dc_efficiency", Type::optional(Type::Float), Field::default(Value::None).ge(0).le(1).allow_inf_nan(false).json_schema_extra(str_dict(vec![("description", Value::from("AC to DC efficiency at the configured maximum power when the profile scales efficiency curves, otherwise constant. 0 disables AC charging. None uses the profile.")), ("examples", Value::List(vec![Value::None, Value::Float(0.95)]))])))
        .field("dc_to_ac_efficiency", Type::optional(Type::Float), Field::default(Value::None).gt(0).le(1).allow_inf_nan(false).json_schema_extra(str_dict(vec![("description", Value::from("DC to AC efficiency at the configured maximum power when the profile scales efficiency curves, otherwise constant. None uses the profile.")), ("examples", Value::List(vec![Value::None, Value::Float(0.95)]))])))
        .field("dc_to_ac_efficiency_curve", Type::optional(Type::list(Type::Tuple(vec![Type::Float, Type::Float]))), Field::default(Value::None).json_schema_extra(str_dict(vec![("description", Value::from("DC to AC efficiency over the load fraction of the nominal power. Replaces 'dc_to_ac_efficiency' and the curve of the profile. None uses these.")), ("examples", Value::List(vec![Value::None, Value::List(vec![Value::List(vec![Value::Float(0.05), Value::Float(0.9)]), Value::List(vec![Value::Float(1.0), Value::Float(0.96)])])]))])))
        .field("ac_charge_limits_total_charge", Type::optional(Type::Bool), Field::default(Value::None).json_schema_extra(str_dict(vec![("description", Value::from("Whether the AC charge power limit also limits PV charging. None uses the profile.")), ("examples", Value::List(vec![Value::None, Value::Bool(true)]))])))
        .field_validator(
            &["dc_to_ac_efficiency_curve"],
            "_validate_dc_to_ac_efficiency_curve",
            after(validate_efficiency_curve),
        )
        .build()
}

/// `InverterCommonSettings` with the given class name, whose computed fields read the
/// inverter profiles of `store`.
#[must_use]
pub fn inverter_common_settings_builder(
    name: &str,
    store: Arc<dyn InverterProfileStore>,
) -> ModelBuilder {
    let adjustment = inverter_profile_adjustment();
    let factory_class = Arc::clone(&adjustment);
    let adjustment_factory = move || model_construct(&factory_class, Vec::new());
    let builder = devices_base_settings_builder(name)
        .field("inverter_profile", Type::Str, Field::default(Value::from("generic-hybrid")).min_length(1).json_schema_extra(str_dict(vec![("description", Value::from("Name of the inverter profile (without '.json') providing the nominal power, efficiency curves, AC charge power limit and power derating. Differences of this unit go into 'profile_adjustment'.")), ("examples", Value::List(vec![Value::from("generic-hybrid")])), ("x-scope", Value::List(vec![Value::from("OHMRAKEL42")]))])))
        .field("profile_adjustment", Type::Model(Arc::clone(&adjustment)), Field::try_factory("InverterProfileAdjustment", adjustment_factory).json_schema_extra(str_dict(vec![("description", Value::from("How this inverter unit differs from its inverter profile: nominal power and installation limits.")), ("examples", Value::List(vec![str_dict(vec![("nominal_power_w", Value::from(10000))])])), ("x-scope", Value::List(vec![Value::from("OHMRAKEL42")]))])))
        .field("dc_to_ac_efficiency_reference_load_fraction", Type::Float, Field::default(Value::Float(0.06)).ge(0).le(1).json_schema_extra(str_dict(vec![("description", Value::from("Load fraction of the effective maximum power (0–1) at which the DC→AC efficiency curve is evaluated to value stored battery energy without a specific conversion (remaining energy at the end of the horizon, AC charge break-even). Should represent the typical load served by the battery, e.g. the night-time base load. Default 0.06.")), ("examples", Value::List(vec![Value::Float(0.06), Value::Float(0.1)])), ("x-scope", Value::List(vec![Value::from("OHMRAKEL42")]))])))
        .field("battery_id", Type::optional(Type::Str), Field::default(Value::None).json_schema_extra(str_dict(vec![("description", Value::from("Device ID of the battery.")), ("examples", Value::List(vec![Value::None])), ("x-scope", Value::List(vec![Value::from("OHMRAKEL42")]))])))
        ;
    computed_fields(builder, &store)
}

/// `InverterCommonSettings`, one class per store: the same store returns the same class.
#[must_use]
pub fn inverter_common_settings(store: Arc<dyn InverterProfileStore>) -> Arc<ModelClass> {
    static CLASSES: ClassRegistry<dyn InverterProfileStore> = ClassRegistry::new();
    CLASSES.class(&store, || {
        inverter_common_settings_builder("InverterCommonSettings", Arc::clone(&store)).build()
    })
}

fn effective(
    builder: ModelBuilder,
    store: &Arc<dyn InverterProfileStore>,
    name: &str,
    description: &str,
    value: fn(&InverterOperatingParameters) -> f64,
) -> ModelBuilder {
    let store = Arc::clone(store);
    builder.try_computed_field(
        name,
        Type::optional(Type::Float),
        Some(description),
        move |model| match effective_parameters(model, store.as_ref()) {
            Ok(parameters) => Ok(parameters.map_or(Value::None, |p| Value::Float(value(&p)))),
            Err(error) => Err(PyErrorValue {
                class: error.class_name().to_owned(),
                message: error.message().to_owned(),
            }),
        },
    )
}

fn computed_fields(builder: ModelBuilder, store: &Arc<dyn InverterProfileStore>) -> ModelBuilder {
    let builder = effective(
        builder,
        store,
        "effective_nominal_power_w",
        "Effective nominal AC power [W]: profile adjustment, else profile.",
        |p| p.nominal_power_w,
    );
    let builder = effective(
        builder,
        store,
        "effective_max_power_w",
        "Maximum AC power [W] at the reference temperature, derated and capped.",
        |p| p.max_power_w,
    );
    let builder = effective(
        builder,
        store,
        "effective_max_ac_charge_power_w",
        "AC charge power limit [W] at the reference temperature; 0 disables AC charging.",
        |p| p.max_ac_charge_power_w,
    );
    let builder = effective(
        builder,
        store,
        "effective_dc_to_ac_efficiency",
        "DC→AC efficiency at the reference load fraction.",
        |p| p.dc_to_ac_efficiency,
    );
    let builder = effective(
        builder,
        store,
        "effective_ac_to_dc_efficiency",
        "AC→DC efficiency at the AC charge power limit.",
        |p| p.ac_to_dc_efficiency,
    );
    builder
        .computed_field(
            "measurement_key_temperature_degc",
            Type::Str,
            Some("Measurement key for the ambient temperature of the inverter [degC]."),
            |model| {
                Value::from(format!(
                    "{}-temperature-degc",
                    field(model, "device_id").str()
                ))
            },
        )
        .computed_field(
            "measurement_keys",
            Type::list(Type::Str),
            Some("Measurement keys for this inverter: the ambient temperature."),
            |model| {
                Value::List(vec![Value::from(format!(
                    "{}-temperature-degc",
                    field(model, "device_id").str()
                ))])
            },
        )
}

/// `_effective_parameters`: the parameters at the reference operating point, `None` if the
/// inverter cannot be resolved.
///
/// # Errors
///
/// What Python lets through `except ValueError`: an exception of the store that is no
/// `OSError` or `ValueError`, an exception of the resolution that is no `ValueError`
/// (`IndexError` of a lookup, `ZeroDivisionError`). The computed fields raise it, and so
/// the dumps and the repr of the settings.
pub fn effective_parameters(
    model: &ModelInstance,
    store: &dyn InverterProfileStore,
) -> Result<Option<InverterOperatingParameters>, InverterError> {
    let settings = InverterSettings::from_instance(model);
    let resolved = load_inverter_profile(&settings, store).and_then(|profile| {
        resolve_inverter_parameters(
            &settings,
            &profile,
            &InverterOperatingPoint::default(),
            false,
            store.curves(),
        )
    });
    match resolved {
        Ok(parameters) => Ok(Some(parameters)),
        Err(error) if error.is_value_error() => Ok(None),
        Err(error) => Err(error),
    }
}

/// An exception of the store as the error of the resolution.
fn store_error(error: ProfileError) -> InverterError {
    crate::inverterresolution::lookup_error(error)
}

/// `_load_inverter_profile`: the compiled profile, or an error naming the inverter.
fn load_inverter_profile(
    settings: &InverterSettings,
    store: &dyn InverterProfileStore,
) -> Result<Arc<InverterProfile>, InverterError> {
    store.get(&settings.inverter_profile).map_err(|error| {
        if error.class == "InverterResolutionError" {
            store_error(error)
        } else if error.is_os_or_value_error() {
            InverterError::Resolution(format!(
                "Inverter '{}': inverter profile '{}' is not usable: {}",
                settings.device_id, settings.inverter_profile, error.message
            ))
        } else {
            store_error(error)
        }
    })
}

/// A validated `InverterCommonSettings` instance with the profile store of its methods.
///
/// Python logs some problems with `logger.error` and `logger.warning`; the port appends
/// these messages to the `errors` and `warnings` arguments.
#[derive(Clone)]
pub struct InverterDevice {
    /// The fields the resolution reads.
    pub settings: InverterSettings,
    store: Arc<dyn InverterProfileStore>,
}

impl InverterDevice {
    /// The device of a validated instance.
    #[must_use]
    pub fn new(model: &ModelInstance, store: Arc<dyn InverterProfileStore>) -> Self {
        Self {
            settings: InverterSettings::from_instance(model),
            store,
        }
    }

    /// `get_inverter_profile`.
    ///
    /// # Errors
    ///
    /// The exception of the store.
    pub fn get_inverter_profile(&self) -> Result<Arc<InverterProfile>, ProfileError> {
        self.store.get(&self.settings.inverter_profile)
    }

    /// `_load_inverter_profile`.
    ///
    /// # Errors
    ///
    /// `InverterResolutionError` for a profile that does not exist, cannot be read or is
    /// invalid; another exception of the store as it is.
    pub fn load_inverter_profile(&self) -> Result<Arc<InverterProfile>, InverterError> {
        load_inverter_profile(&self.settings, self.store.as_ref())
    }

    /// `measure_operating_point`: the ambient temperature, 45 degC if unavailable.
    pub fn measure_operating_point(
        &self,
        source: &dyn MeasurementSource,
        warnings: &mut Vec<String>,
    ) -> InverterOperatingPoint {
        measure_operating_point(&self.settings.device_id, source, warnings)
    }

    /// `resolve_operating_parameters`: at an operating point, 45 degC for `None`.
    ///
    /// # Errors
    ///
    /// `InverterResolutionError` if the profile is not usable or the parameters cannot be
    /// resolved.
    pub fn resolve_operating_parameters(
        &self,
        operating_point: Option<InverterOperatingPoint>,
    ) -> Result<InverterOperatingParameters, InverterError> {
        let profile = self.load_inverter_profile()?;
        resolve_inverter_parameters(
            &self.settings,
            &profile,
            &operating_point.unwrap_or_default(),
            false,
            self.store.curves(),
        )
    }

    /// `resolve_current_operating_parameters`: at the measured ambient temperature.
    ///
    /// # Errors
    ///
    /// See [`Self::resolve_operating_parameters`].
    pub fn resolve_current_operating_parameters(
        &self,
        source: &dyn MeasurementSource,
        warnings: &mut Vec<String>,
    ) -> Result<InverterOperatingParameters, InverterError> {
        let operating_point = self.measure_operating_point(source, warnings);
        self.resolve_operating_parameters(Some(operating_point))
    }

    /// `resolve_operating_parameters_or_defaults`: the parameters for the optimizations,
    /// with defaults for configuration errors. With `report`, the messages Python logs are
    /// logged and appended to `warnings` (zero power) and `errors` (the defaults used).
    ///
    /// # Errors
    ///
    /// Python's method never raises for a configuration error; an exception of the store
    /// that is no `OSError` or `ValueError`, or the `ValueError` of a curve without value,
    /// goes through.
    pub fn resolve_operating_parameters_or_defaults(
        &self,
        operating_point: Option<InverterOperatingPoint>,
        report: bool,
        warnings: &mut Vec<String>,
        errors: &mut Vec<String>,
    ) -> Result<InverterOperatingParameters, InverterError> {
        let operating_point = operating_point.unwrap_or_default();
        let mut problems: Vec<String> = Vec::new();
        let mut defaults: Vec<String> = Vec::new();
        let mut profile: Option<Arc<InverterProfile>> = None;
        match self.load_inverter_profile() {
            Ok(found) => profile = Some(found),
            Err(InverterError::Resolution(message)) => {
                problems.push(message);
                if self.settings.inverter_profile != INVERTER_DEFAULT_PROFILE {
                    match self.store.get(INVERTER_DEFAULT_PROFILE) {
                        Ok(found) => {
                            profile = Some(found);
                            defaults.push(format!("inverter profile '{INVERTER_DEFAULT_PROFILE}'"));
                        }
                        Err(error)
                            if error.is_os_or_value_error()
                                || error.class == "InverterResolutionError" =>
                        {
                            problems.push(error.message);
                        }
                        Err(error) => return Err(store_error(error)),
                    }
                }
            }
            Err(error) => return Err(error),
        }
        let mut parameters: Option<InverterOperatingParameters> = None;
        if let Some(profile) = &profile {
            let mut settings = self.settings.clone();
            match resolve_nominal_power_w(&settings, profile) {
                Ok(_) => {}
                Err(InverterError::Resolution(message)) => {
                    problems.push(message);
                    defaults.push(format!(
                        "nominal power {INVERTER_FALLBACK_NOMINAL_POWER_G} W"
                    ));
                    settings.adjustment.nominal_power_w = Some(INVERTER_FALLBACK_NOMINAL_POWER_W);
                }
                Err(error) => return Err(error),
            }
            let resolved = resolve_inverter_parameters(
                &settings,
                profile,
                &operating_point,
                true,
                self.store.curves(),
            )?;
            if resolved.max_power_w == 0.0 && report {
                let message = format!(
                    "Inverter '{}': its profile allows no power at the ambient temperature. It \
                     is planned with 0 W.",
                    self.settings.device_id
                );
                eos_log::warning!(MODULE, "{message}");
                warnings.push(message);
            }
            parameters = Some(resolved);
        }
        let parameters = match parameters {
            Some(parameters) => parameters,
            None => {
                let (parameters, fallback_defaults) = resolve_inverter_parameters_without_profile(
                    &self.settings,
                    &operating_point,
                    self.store.curves(),
                )?;
                defaults.extend(fallback_defaults);
                parameters
            }
        };
        if !problems.is_empty() && report {
            let message = format!(
                "{} Using defaults for the optimization: {}.",
                problems.join(" "),
                defaults.join(", ")
            );
            eos_log::error!(MODULE, "{message}");
            errors.push(message);
        }
        Ok(parameters)
    }

    /// `resolve_current_operating_parameters_or_defaults`: at the measured temperature.
    /// Python's debug log of the result is not ported.
    ///
    /// # Errors
    ///
    /// See [`Self::resolve_operating_parameters_or_defaults`].
    pub fn resolve_current_operating_parameters_or_defaults(
        &self,
        source: &dyn MeasurementSource,
        report: bool,
        warnings: &mut Vec<String>,
        errors: &mut Vec<String>,
    ) -> Result<InverterOperatingParameters, InverterError> {
        let operating_point = self.measure_operating_point(source, warnings);
        self.resolve_operating_parameters_or_defaults(
            Some(operating_point),
            report,
            warnings,
            errors,
        )
    }

    /// `uses_profile`.
    #[must_use]
    pub fn uses_profile(&self, kind: &str, name: &str) -> bool {
        kind == INVERTER_PROFILE_KIND && name == self.settings.inverter_profile
    }

    /// `check_profile`: `(errors, warnings)`.
    ///
    /// # Errors
    ///
    /// An exception that is no `InverterResolutionError` (Python lets it through).
    pub fn check_profile(&self) -> Result<(Vec<String>, Vec<String>), InverterError> {
        match self.resolve_operating_parameters(None) {
            Ok(parameters) => Ok((
                Vec::new(),
                check_inverter_adjustment(&self.settings, &parameters),
            )),
            Err(InverterError::Resolution(message)) => Ok((vec![message], Vec::new())),
            Err(error) => Err(error),
        }
    }

    /// `to_inverter_params`: the inverter parameters of the optimizer, resolved at the
    /// reference operating point without a snapshot.
    ///
    /// # Errors
    ///
    /// See [`Self::resolve_operating_parameters`], only without a snapshot.
    pub fn to_inverter_params(
        &self,
        operating_parameters: Option<&InverterOperatingParameters>,
        battery_index: Option<usize>,
    ) -> Result<InverterParams, InverterError> {
        let resolved;
        let p = match operating_parameters {
            Some(p) => p,
            None => {
                resolved = self.resolve_operating_parameters(None)?;
                &resolved
            }
        };
        let curve = |points: &Vec<(f64, f64)>| (!points.is_empty()).then(|| points.clone());
        Ok(InverterParams {
            max_power_w: p.max_power_w,
            battery_index,
            dc_to_ac_efficiency: p.dc_to_ac_efficiency,
            ac_to_dc_efficiency: p.ac_to_dc_efficiency,
            dc_to_ac_efficiency_curve: curve(&p.dc_to_ac_efficiency_curve),
            ac_to_dc_efficiency_curve: curve(&p.ac_to_dc_efficiency_curve),
            max_ac_charge_power_w: Some(p.max_ac_charge_power_w),
            ac_charge_limits_total_charge: p.ac_charge_limits_total_charge,
            dc_to_ac_efficiency_reference_load_fraction: self
                .settings
                .dc_to_ac_efficiency_reference_load_fraction,
            standby_power_w: p.standby_power_w,
        })
    }
}
