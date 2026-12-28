//! `devices/settings/batterysettings.py`: the settings of batteries and electric vehicles,
//! their validators and the methods that resolve them; and
//! `measurement/batterycapacity.py:BatteryCapacityEstimationSettings`, a field of them.
//!
//! The profile store and the measurements are arguments: [`batteries_common_settings`]
//! takes the store its computed fields read, [`BatteryDevice`] the store of the methods.

use std::sync::{Arc, OnceLock};

use eos_models::storage::{DEFAULT_CHARGE_RATES, StorageParams};
use eos_pydantic::model::model_construct;
use eos_pydantic::schema::{Config, Extra, Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Int, ModelInstance, PyErrorValue, Value};
use eos_pydantic_time::aware_datetime;

use crate::batterymeasurement::{BatteryMeasurementKeys, measure_operating_point};
use crate::batteryresolution::{
    BATTERY_FALLBACK_CAPACITY_WH, BatteryError, BatteryFullCharge, BatteryOperatingParameters,
    BatteryOperatingPoint, BatteryPowerCurves, BatterySettings, int_to_float, profile_peak_power_w,
    resolve_battery_parameters, resolve_battery_parameters_without_profile,
    resolve_battery_power_curves, resolve_full_charge, resolve_nominal_capacity_wh,
    resolve_soc_range,
};
use crate::common::{
    ClassRegistry, after, before, field, float_of, float_str, floats, instance, int_of,
    model_after, settings_base, str_dict, value_error,
};
use crate::devicebasesettings::devices_base_settings_builder;
use crate::devicemeasurement::MeasurementSource;
use crate::devicesabc::validate_soc_value_steps;
use crate::numpyarray::{ArrayError, FloatArray, all_finite, array_f64, array_of_text, unique};
use crate::numpyprint::NdArrayObject;
use crate::profile::{BATTERY_PROFILE_KIND, BatteryProfile, BatteryProfileStore, ProfileError};

const MODULE: &str = "devices.settings.batterysettings";

/// BatteryCapacityEstimate. All output fields are required, including warnings.
pub fn battery_capacity_estimate() -> &'static Arc<ModelClass> {
    static MODEL: OnceLock<Arc<ModelClass>> = OnceLock::new();
    MODEL.get_or_init(|| {
        let mut b = ModelBuilder::new("BatteryCapacityEstimate")
            .module("akkudoktoreos.measurement.batterycapacity")
            .config(Config {
                extra: Extra::Forbid,
                allow_inf_nan: false,
                ..Config::default()
            })
            .field("battery_id", Type::Str, Field::required())
            .field("start", aware_datetime(), Field::required())
            .field("end", aware_datetime(), Field::required())
            .field("soc_reference", Type::Str, Field::required());
        for key in [
            "start_soc_percentage",
            "end_soc_percentage",
            "estimated_capacity_wh",
            "configured_capacity_wh",
            "capacity_change_percentage",
            "model_end_soc_percentage_unclipped",
            "model_soc_error_percentage_points",
            "charge_energy_wh",
            "discharge_energy_wh",
            "stored_energy_change_wh",
            "charging_efficiency",
            "discharging_efficiency",
        ] {
            b = b.field(key, Type::Float, Field::required());
        }
        for key in ["power_key", "positive_power", "integration_method"] {
            b = b.field(key, Type::Str, Field::required());
        }
        b.field("coverage_seconds", Type::Float, Field::required())
            .field("samples_used", Type::Int, Field::required())
            .field("warnings", Type::list(Type::Str), Field::required())
            .build()
    })
}

/// `BATTERY_DEFAULT_CHARGE_RATES`.
pub const BATTERY_DEFAULT_CHARGE_RATES: [f64; 11] =
    [0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0];
/// `BATTERY_DEFAULT_GRID_EXPORT_RATES`.
pub const BATTERY_DEFAULT_GRID_EXPORT_RATES: [f64; 4] = [0.25, 0.5, 0.75, 1.0];
/// `BATTERY_DEFAULT_DISCHARGE_RATES`: factors of the maximum discharge power.
pub const BATTERY_DEFAULT_DISCHARGE_RATES: [f64; 10] =
    [0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0];
/// `BATTERY_DEFAULT_PROFILE`: the battery profile used when the user selects none.
pub const BATTERY_DEFAULT_PROFILE: &str = "generic-lfp";
/// `VEHICLE_DEFAULT_PROFILE`: the battery profile of a vehicle without one.
pub const VEHICLE_DEFAULT_PROFILE: &str = "generic-ev";
/// `_fallback_profile`: the private attribute with the packaged profile that replaces an
/// unusable one.
pub(crate) const FALLBACK_PROFILE_ATTRIBUTE: &str = "_fallback_profile";

// ---------------------------------------------------------------------------
// Declarations
// ---------------------------------------------------------------------------

/// `batterysettings.py:BatteryProfileAdjustment`.
#[must_use]
pub fn battery_profile_adjustment() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_battery_profile_adjustment))
}

/// Declares the class of [`battery_profile_adjustment`], once per process.
fn build_battery_profile_adjustment() -> Arc<ModelClass> {
    settings_base("BatteryProfileAdjustment")
        .field("nominal_capacity_wh", Type::optional(Type::Int), Field::default(Value::None).gt(0).json_schema_extra(str_dict(vec![("description", Value::from("Nominal capacity of the installed battery [Wh]. Replaces the capacity of the battery profile. Required if the profile is generic and provides no capacity. The effective value is available as 'effective_nominal_capacity_wh'.")), ("examples", Value::List(vec![Value::None, Value::from(8000)]))])))
        .field("max_charge_power_w", Type::optional(Type::Float), Field::default(Value::None).gt(0).json_schema_extra(str_dict(vec![("description", Value::from("Maximum charging power of the installation, e.g. the inverter limit [W]. Can only lower the limits of the battery profile. The effective value is available as 'effective_max_charge_power_w'.")), ("examples", Value::List(vec![Value::None, Value::from(5000)]))])))
        .field("max_discharge_power_w", Type::optional(Type::Float), Field::default(Value::None).gt(0).json_schema_extra(str_dict(vec![("description", Value::from("Maximum discharging power of the installation, e.g. the inverter limit [W]. Can only lower the limits of the battery profile. The effective value is available as 'effective_max_discharge_power_w'.")), ("examples", Value::List(vec![Value::None, Value::from(5000)]))])))
        .field("full_charge_interval_days", Type::optional(Type::Float), Field::default(Value::None).gt(0).allow_inf_nan(false).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Maximum number of days between two full charges of a stationary battery [d]. Replaces the interval of the battery profile. When the next full charge falls due within the optimization horizon, the maximum state of charge is raised to 'full_charge_soc_percentage'. The periodic full charge is disabled if neither this nor the profile sets an interval. Ignored for electric vehicles. The effective value is available as 'effective_full_charge_interval_days'.")), ("examples", Value::List(vec![Value::None, Value::from(21)]))])))
        .field("full_charge_detect_percentage", Type::optional(Type::Int), Field::default(Value::None).ge(1).le(100).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Measured state of charge from which the battery counts as fully charged [%]. Replaces the threshold of the battery profile. The effective value is available as 'effective_full_charge_detect_percentage'.")), ("examples", Value::List(vec![Value::None, Value::from(98)]))])))
        .field("charge_efficiency", Type::optional(Type::Float), Field::default(Value::None).gt(0).le(1).allow_inf_nan(false).json_schema_extra(str_dict(vec![("description", Value::from("Charging efficiency at the configured maximum power when the profile scales efficiency curves, otherwise constant. None uses the profile.")), ("examples", Value::List(vec![Value::None, Value::Float(0.95)]))])))
        .field("discharge_efficiency", Type::optional(Type::Float), Field::default(Value::None).gt(0).le(1).allow_inf_nan(false).json_schema_extra(str_dict(vec![("description", Value::from("Discharging efficiency at the configured maximum power when the profile scales efficiency curves, otherwise constant. None uses the profile.")), ("examples", Value::List(vec![Value::None, Value::Float(0.95)]))])))
        .build()
}

/// `measurement/batterycapacity.py:BatteryCapacityEstimationSettings`. Only a
/// battery-terminal DC power channel is supported, not inverter AC.
#[must_use]
pub fn battery_capacity_estimation_settings() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_battery_capacity_estimation_settings))
}

/// Declares the class of [`battery_capacity_estimation_settings`], once per process.
fn build_battery_capacity_estimation_settings() -> Arc<ModelClass> {
    settings_base("BatteryCapacityEstimationSettings")
        .field("power_key", Type::Str, Field::required().min_length(1))
        .field(
            "positive_power",
            Type::Literal(vec![Value::from("charging"), Value::from("discharging")]),
            Field::required(),
        )
        .field(
            "measurement_boundary",
            Type::Literal(vec![Value::from("battery_dc")]),
            Field::default(Value::from("battery_dc")),
        )
        .field(
            "min_soc_change_percentage",
            Type::Float,
            Field::default(Value::from(20)).gt(0).le(100),
        )
        .field(
            "max_duration_hours",
            Type::Float,
            Field::default(Value::from(168)).gt(0).le(744),
        )
        .build()
}

/// The `ValidationError` line or the exception of a numpy conversion in a validator.
fn array_error(error: ArrayError) -> FnError {
    match error {
        ArrayError::Value(message) => FnError::Value(message),
        other => FnError::Other(PyErrorValue {
            class: other.class_name().to_owned(),
            message: other.message().to_owned(),
        }),
    }
}

/// The array of a rate validator: `re.split` of a str, else `np.array(v, dtype=float)`.
fn rates_array(value: &Value) -> Result<FloatArray, FnError> {
    match value.as_str_like() {
        Some(text) => array_of_text(text),
        None => array_f64(value),
    }
    .map_err(array_error)
}

/// `validate_and_sort_grid_export_rates`: a finite, sorted, duplicate-free list in
/// \]0, 1\].
fn validate_and_sort_grid_export_rates(value: &Value) -> Result<Value, FnError> {
    if matches!(value, Value::None) {
        return Ok(floats(&BATTERY_DEFAULT_GRID_EXPORT_RATES));
    }
    let array = rates_array(value)?;
    if array.ndim() != 1 {
        return Err(value_error(
            "grid_export_rates must be a one-dimensional list.",
        ));
    }
    if !all_finite(&array) {
        return Err(value_error("grid_export_rates must contain finite values."));
    }
    if array.data.iter().any(|rate| *rate <= 0.0) || array.data.iter().any(|rate| *rate > 1.0) {
        return Err(value_error("grid_export_rates must be within ]0.0, 1.0]."));
    }
    Ok(floats(&unique(&array)))
}

/// `validate_and_sort_charge_rates`: a numpy array ([`NdArrayObject`]), which the list
/// validation of pydantic converts in lax mode and refuses in strict mode.
fn validate_and_sort_charge_rates(value: &Value) -> Result<Value, FnError> {
    if matches!(value, Value::None) {
        return Ok(NdArrayObject::value(BATTERY_DEFAULT_CHARGE_RATES.to_vec()));
    }
    let array = rates_array(value)?;
    if array.size() == 0 {
        return Err(value_error("charge_rates must contain at least one value."));
    }
    if array.ndim() != 1 || !all_finite(&array) {
        return Err(value_error(
            "charge_rates must be a one-dimensional list of finite values.",
        ));
    }
    if array.data.iter().any(|rate| *rate < 0.0) || array.data.iter().any(|rate| *rate > 1.0) {
        return Err(value_error("charge_rates must be within [0.0, 1.0]."));
    }
    Ok(NdArrayObject::value(unique(&array)))
}

/// `validate_and_sort_discharge_rates`: a finite, sorted, duplicate-free list in
/// \]0, 1\], `[]` for an empty input.
fn validate_and_sort_discharge_rates(value: &Value) -> Result<Value, FnError> {
    if matches!(value, Value::None) {
        return Ok(floats(&BATTERY_DEFAULT_DISCHARGE_RATES));
    }
    let array = rates_array(value)?;
    if array.size() == 0 {
        return Ok(Value::List(Vec::new()));
    }
    if array.ndim() != 1 || !all_finite(&array) {
        return Err(value_error(
            "discharge_rates must be a one-dimensional list of finite values.",
        ));
    }
    if array.data.iter().any(|rate| *rate <= 0.0) || array.data.iter().any(|rate| *rate > 1.0) {
        return Err(value_error("discharge_rates must be within ]0.0, 1.0]."));
    }
    Ok(floats(&unique(&array)))
}

/// `_validate_soc_range`, the model validator in mode `after`.
fn validate_soc_range(model: &ModelInstance) -> Result<(), FnError> {
    let int = |name: &str| int_of(field(model, name));
    let (min_soc, max_soc) = (int("min_soc_percentage"), int("max_soc_percentage"));
    if let (Some(min_soc), Some(max_soc)) = (min_soc, max_soc) {
        if min_soc > max_soc {
            return Err(value_error(
                "min_soc_percentage must be <= max_soc_percentage",
            ));
        }
        if let Some(reserve) = int("reserve_soc_percentage")
            && !(min_soc <= reserve && reserve <= max_soc)
        {
            return Err(value_error(
                "reserve_soc_percentage must be between min_soc_percentage and \
                 max_soc_percentage",
            ));
        }
        if let Some(sequence) = instance(field(model, "reserve_soc_time_windows"))
            && let Value::List(windows) = field(sequence, "windows")
        {
            for window in windows.iter().filter_map(instance) {
                if let Some(reserve) = float_of(field(window, "value"))
                    && !(min_soc as f64 <= reserve && reserve <= max_soc as f64)
                {
                    return Err(value_error(
                        "reserve_soc_time_windows values must be between min_soc_percentage and max_soc_percentage",
                    ));
                }
            }
        }
    }
    let adjustment = instance(field(model, "profile_adjustment"));
    let detect = adjustment.and_then(|a| int_of(field(a, "full_charge_detect_percentage")));
    if let (Some(detect), Some(full)) = (detect, int("full_charge_soc_percentage"))
        && detect > full
    {
        return Err(value_error(
            "profile_adjustment.full_charge_detect_percentage must be <= \
             full_charge_soc_percentage",
        ));
    }
    let max_charge = adjustment.and_then(|a| float_of(field(a, "max_charge_power_w")));
    if let (Some(min_charge), Some(max_charge)) =
        (float_of(field(model, "min_charge_power_w")), max_charge)
        && min_charge > max_charge
    {
        return Err(value_error(
            "min_charge_power_w must be <= profile_adjustment.max_charge_power_w",
        ));
    }
    Ok(())
}

/// `BatteriesCommonSettings` with the given class name, whose computed fields read the
/// battery profiles of `store`.
#[must_use]
pub fn batteries_common_settings_builder(
    name: &str,
    store: Arc<dyn BatteryProfileStore>,
) -> ModelBuilder {
    let capacity_estimation = battery_capacity_estimation_settings();
    let adjustment = battery_profile_adjustment();
    let factory_class = Arc::clone(&adjustment);
    let adjustment_factory = move || model_construct(&factory_class, Vec::new());
    let builder = devices_base_settings_builder(name)
        .private_attr(FALLBACK_PROFILE_ATTRIBUTE, || {
            Value::from(BATTERY_DEFAULT_PROFILE)
        })
        .field("capacity_estimation", Type::optional(Type::Model(Arc::clone(&capacity_estimation))), Field::default(Value::None))
        .field("capacity_estimate", Type::optional(Type::Model(Arc::clone(battery_capacity_estimate()))), Field::default(Value::None).description("Last explicitly stored capacity estimate; does not override the effective nominal capacity."))
        .field("battery_profile", Type::Str, Field::default(Value::from("generic-lfp")).min_length(1).json_schema_extra(str_dict(vec![("description", Value::from("Name of the battery profile (without '.json') providing the nominal capacity, power limits, efficiency curves and technical SOC bounds. Differences of this unit go into 'profile_adjustment'.")), ("examples", Value::List(vec![Value::from("generic-lfp")]))])))
        .field("profile_adjustment", Type::Model(Arc::clone(&adjustment)), Field::try_factory("BatteryProfileAdjustment", adjustment_factory).json_schema_extra(str_dict(vec![("description", Value::from("How this battery unit differs from its battery profile: nominal capacity, installation power limits and periodic full charge.")), ("examples", Value::List(vec![str_dict(vec![("nominal_capacity_wh", Value::from(8000)), ("max_charge_power_w", Value::from(5000))])]))])))
        .field("levelized_cost_of_storage_amt_kwh", Type::Float, Field::default(Value::Float(0.0)).ge(0).allow_inf_nan(false).json_schema_extra(str_dict(vec![("description", Value::from("Levelized cost of storage (LCOS), the average lifetime cost of delivering one kWh [€/kWh].")), ("examples", Value::List(vec![Value::Float(0.12)]))])))
        .field("min_charge_power_w", Type::optional(Type::Float), Field::default(Value::from(50)).gt(0).allow_inf_nan(false).json_schema_extra(str_dict(vec![("description", Value::from("Minimum charging power [W]. Charge rates below it at the highest charging power are not planned.")), ("examples", Value::List(vec![Value::from(50)]))])))
        .field("charge_rates", Type::optional(Type::list(Type::Float)), Field::default(Value::List(vec![Value::Float(0.0), Value::Float(0.1), Value::Float(0.2), Value::Float(0.3), Value::Float(0.4), Value::Float(0.5), Value::Float(0.6), Value::Float(0.7), Value::Float(0.8), Value::Float(0.9), Value::Float(1.0)])).json_schema_extra(str_dict(vec![("description", Value::from("Charge rates as factor of maximum charging power [0.00 ... 1.00]. None triggers fallback to default charge-rates.")), ("examples", Value::List(vec![Value::List(vec![Value::Float(0.0), Value::Float(0.25), Value::Float(0.5), Value::Float(0.75), Value::Float(1.0)]), Value::None]))])))
        .field("charge_power_step_w", Type::optional(Type::Float), Field::default(Value::None).ge(10.0).allow_inf_nan(false).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Finest step in which the charge power of the device can be set [W]. With a grid import limit, the optimizer can then use every multiple of it between the smallest and the largest positive charge rate to fill the limit. Without a limit it changes nothing. Set it only if the adapter or flow applies the operation_mode_factor of grid charging in these steps. null means only the charge rates.")), ("examples", Value::List(vec![Value::None, Value::from(100)]))])))
        .field("adapter_supports_discharge_limit", Type::Bool, Field::default(Value::Bool(false)).description("Enable staged discharge only if the adapter or flow controlling this battery applies SELF_CONSUMPTION's operation_mode_factor as a discharge power ceiling. When false, the planner uses only on/off discharge."))
        .field("adapter_supports_peak_shaving", Type::Bool, Field::default(Value::Bool(false)).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Enable only if the adapter or flow controlling this battery applies peak_shaving_threshold_w of its instructions. With a grid import limit, the plan then expects that the battery, where the operation mode holds it, still covers the import above the limit, and that its grid charging is reduced to stay within the limit. With a reserve ('reserve_soc_percentage', 'reserve_mode' 'window'), the instructions inside the reserve windows carry the grid import the plan expects as the threshold (not while the plan charges it from the grid or holds a full charge) and hold the battery where the reserve limits the planned discharge: the reserve then covers only what the house draws beyond the plan. Without a limit and without such a reserve it changes nothing. Stationary batteries only.")), ("examples", Value::List(vec![Value::Bool(false), Value::Bool(true)]))])))
        .field("adapter_supports_pv_charge_limit", Type::Bool, Field::default(Value::Bool(false)).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Enable only if the adapter or flow controlling this battery applies pv_charge_limit_w of its instructions as the highest power the battery takes from PV surplus. With a grid export limit, the plan may then feed PV in up to the limit first and charge only the rest, per time step. Without an export limit it does not change the plan. Stationary batteries only.")), ("examples", Value::List(vec![Value::Bool(false), Value::Bool(true)]))])))
        .field("discharge_rates", Type::optional(Type::list(Type::Float)), Field::factory("<lambda>", || floats(&BATTERY_DEFAULT_DISCHARGE_RATES)).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Discharge ceilings the optimizer may choose per time step, as factor of the maximum discharge power ]0.00 ... 1.00]. The battery then covers at most this share of the maximum power of the load that is left, never more than the load. An empty list or [1.0] allows plain on/off discharging. None uses the default levels 0.1 ... 1.0. Stationary batteries only.")), ("examples", Value::List(vec![Value::List(vec![Value::Float(0.1), Value::Float(0.2), Value::Float(0.3), Value::Float(0.4), Value::Float(0.5), Value::Float(0.6), Value::Float(0.7), Value::Float(0.8), Value::Float(0.9), Value::Float(1.0)]), Value::List(vec![Value::Float(1.0)]), Value::List(vec![])]))])))
        .field("pv_charge_switchable", Type::Bool, Field::default(Value::Bool(false)).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Whether the optimizer may switch off charging from PV surplus per time step (for example to keep capacity for cheaper grid energy). A step without PV charging is a step without discharging, grid charging and export (operation mode IDLE). False keeps PV charging always on, as the former optimizers did when no direct marketing is active. Stationary batteries only.")), ("examples", Value::List(vec![Value::Bool(false), Value::Bool(true)]))])))
        .field("min_soc_percentage", Type::Int, Field::default(Value::from(0)).ge(0).le(100).json_schema_extra(str_dict(vec![("description", Value::from("Minimum state of charge (SOC) as percentage of capacity [%]. This is the target SoC for charging. Raised to the technical minimum SOC of the battery profile if that is higher.")), ("examples", Value::List(vec![Value::from(10)]))])))
        .field("max_soc_percentage", Type::Int, Field::default(Value::from(100)).ge(0).le(100).json_schema_extra(str_dict(vec![("description", Value::from("Maximum state of charge (SOC) as percentage of capacity [%]. Lowered to the technical maximum SOC of the battery profile if that is lower.")), ("examples", Value::List(vec![Value::from(100)]))])))
        .field("grid_export_rates", Type::optional(Type::list(Type::Float)), Field::default(Value::List(vec![Value::Float(0.25), Value::Float(0.5), Value::Float(0.75), Value::Float(1.0)])).json_schema_extra(str_dict(vec![("description", Value::from("Battery-to-grid export rates as factor of maximum discharge power ]0.00 ... 1.00]. Available to algorithms that explicitly enable battery-to-grid export; configuring rates alone does not enable export. [] disables battery export, [1.0] selects full-power export. None uses the default export rates.")), ("examples", Value::List(vec![Value::List(vec![Value::Float(0.25), Value::Float(0.5), Value::Float(0.75), Value::Float(1.0)]), Value::List(vec![]), Value::List(vec![Value::Float(1.0)]), Value::None]))])))
        .field("min_soc_deadline_datetime", Type::optional(eos_pydantic_time::pendulum_datetime()), Field::default(Value::None).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Absolute moment by which 'min_soc_percentage' has to be reached (departure time). A date time without timezone is read as local time of the configured location ('general.timezone'). None means end of the optimization horizon.")), ("examples", Value::List(vec![Value::None, Value::from("2026-07-16T07:00:00+02:00")]))])))
        .field("min_soc_max_duration_h", Type::optional(Type::Float), Field::default(Value::None).gt(0).allow_inf_nan(false).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Maximum time from the start of the optimization until 'min_soc_percentage' has to be reached [h]. Combined with 'min_soc_deadline_datetime' the earlier of the two applies. The time starts again with every run: with periodic runs the charging can be put off again and again. Use 'min_soc_deadline_datetime' there.")), ("examples", Value::List(vec![Value::None, Value::Float(6.0)]))])))
        .field("charge_start_datetime", Type::optional(eos_pydantic_time::pendulum_datetime()), Field::default(Value::None).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Earliest absolute moment from which the electric vehicle may charge (electric vehicles only; ignored for stationary batteries), e.g. the expected plug-in time of a vehicle that is not connected yet. A slot that begins before this moment is not used for charging; a moment already reached is no limit. 'min_soc_deadline_datetime' only sets when the target has to be reached. If the deadline is not after this moment, the target applies at the end of the optimization horizon, with a warning. A date time without timezone is read as local time of the configured location ('general.timezone'). None means the vehicle can charge from the start of the optimization.")), ("examples", Value::List(vec![Value::None, Value::from("2026-07-15T20:00:00+02:00")]))])))
        .field("soc_value_steps", Type::optional(Type::list(Type::Tuple(vec![Type::Float, Type::Float]))), Field::default(Value::None).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Electric vehicles only; ignored for stationary batteries. Value of the energy stored in the vehicle above 'min_soc_percentage', as steps [[soc_percentage, amount_per_kwh], ...] with strictly ascending state of charge in ]0, 100] and finite amounts that are not negative and do not rise with the state of charge. Every kWh stored (after the charging losses) between the previous step (at first 'min_soc_percentage') and the state of charge of a step, at most 'max_soc_percentage', is credited with the amount of the step [€/kWh] at the moment the target is checked: the deadline, or else the end of the optimization horizon. The optimizer then charges beyond the target where that costs less than it is worth, e.g. in a cheap night or from PV surplus. Energy below the target earns nothing, so the target keeps its penalty. High amounts can outweigh the penalty of the grid import limit (10 per kWh by default), so the plan can exceed the limit: with 5 per kWh and a short time until the departure, a plan took 8.46 kW with a limit of 8 kW. None or an empty list: energy above the target is worth nothing.")), ("examples", Value::List(vec![Value::None, Value::List(vec![Value::List(vec![Value::from(80), Value::Float(0.25)])]), Value::List(vec![Value::List(vec![Value::from(60), Value::Float(0.3)]), Value::List(vec![Value::from(80), Value::Float(0.22)])])]))])))
        .field("full_charge_soc_percentage", Type::Int, Field::default(Value::from(100)).ge(1).le(100).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("State of charge a periodic full charge has to reach [%]. May be above 'max_soc_percentage', which then applies on the other days. Capped by the technical maximum SOC of the battery profile. The interval comes from the battery profile or 'profile_adjustment.full_charge_interval_days'.")), ("examples", Value::List(vec![Value::from(100)]))])))
        .field("full_charge_allow_grid", Type::Bool, Field::default(Value::Bool(false)).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Enforce a due full charge, charging from the grid if needed. False only raises the maximum state of charge, so that PV surplus can fill the battery, without enforcing the target.")), ("examples", Value::List(vec![Value::Bool(false), Value::Bool(true)]))])))
        .field("full_charge_completion", Type::Literal(vec![Value::from("soc"), Value::from("measurement")]), Field::default(Value::from("soc")).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("When a periodic full charge counts as done. 'soc': as soon as the measured state of charge reaches the detection threshold once. 'measurement': when the completion counter 'measurement_key_full_charge_completed' goes up. Your own script increments it by whatever rule fits the battery management system (hold time, cell voltage difference, balancing finished). While the counter is pending and the measured state of charge is at or above the detection threshold, an enforced full charge ('full_charge_allow_grid') keeps the battery charging without discharge, see 'full_charge_max_hold_hours'.")), ("examples", Value::List(vec![Value::from("soc"), Value::from("measurement")]))])))
        .field("full_charge_completed_measurement_key", Type::optional(Type::Str), Field::default(Value::None).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Measurement key of the full charge completion counter. Defaults to '<device_id>-full-charge-completed' when null. Only read if 'full_charge_completion' is 'measurement'.")), ("examples", Value::List(vec![Value::None, Value::from("battery1-full-charge-completed")]))])))
        .field("full_charge_hold_hours", Type::optional(Type::Float), Field::default(Value::None).gt(0).allow_inf_nan(false).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Expected time the battery has to stay at 'full_charge_soc_percentage' until your script reports the full charge as done [h]. Only a planning estimate for 'full_charge_completion' 'measurement': the optimizer places the full charge so that the battery can stay full this long before the deadline, e.g. in cheap hours or under PV. Whether the full charge is done still comes only from the completion counter.")), ("examples", Value::List(vec![Value::None, Value::from(4)]))])))
        .field("full_charge_max_hold_hours", Type::Float, Field::default(Value::Float(12.0)).gt(0).allow_inf_nan(false).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Safety limit for 'full_charge_completion' 'measurement' [h]. If the battery has been at or above the detection threshold this long and the completion counter has still not gone up, the battery is no longer held full and an error is logged.")), ("examples", Value::List(vec![Value::Float(12.0)]))])))
        .field("reserve_soc_percentage", Type::optional(Type::Int), Field::default(Value::None).ge(0).le(100).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Reserve for unplanned consumption of a stationary battery [%] (ignored for electric vehicles). Within 'reserve_soc_time_windows' the plan keeps at least this state of charge for the planned consumption and reaches it by each window start, charging from the grid in the cheapest slots if needed. The battery may still discharge into the reserve down to 'min_soc_percentage' for consumption the forecast does not contain: with 'adapter_supports_peak_shaving' it covers the grid import above the planned one from the reserve, otherwise a battery at its reserve is allowed to discharge and spends the reserve on the planned consumption as well. With 'reserve_mode' 'load_margin' the energy up to this state of charge is planned as additional consumption of the windows ahead instead. Between 'min_soc_percentage' and 'max_soc_percentage'; kept within the technical SOC bounds of the battery profile. A window of 'reserve_soc_time_windows' with a 'value' uses that value instead. None disables the reserve in windows without a value.")), ("examples", Value::List(vec![Value::None, Value::from(40)]))])))
        .field("reserve_soc_time_windows", Type::optional(Type::Model(Arc::clone(&eos_timewindow_model::configabc::models().value_time_window_sequence))), Field::default(Value::None).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Time windows in local time in which the reserve has to be available, e.g. different ones on weekends or only in winter months. A window may set its own reserve [%] as 'value' (e.g. more in winter than in summer); the first window that contains a slot applies. None means 06:00-22:00 every day.")), ("examples", Value::List(vec![Value::None, str_dict(vec![("windows", Value::List(vec![str_dict(vec![("start_time", Value::from("06:00")), ("duration", Value::from("16 hours"))])]))]), str_dict(vec![("windows", Value::List(vec![str_dict(vec![("start_time", Value::from("06:00")), ("duration", Value::from("16 hours")), ("month", Value::from(12)), ("value", Value::from(40))]), str_dict(vec![("start_time", Value::from("06:00")), ("duration", Value::from("16 hours")), ("month", Value::from(6)), ("value", Value::from(10))])]))])]))])))
        .field("reserve_mode", Type::Literal(vec![Value::from("window"), Value::from("load_margin")]), Field::default(Value::from("window")).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("How the reserve of a stationary battery is planned (ignored for electric vehicles). 'window': planned discharge stops at the reserve inside the windows, and the reserve is reached by each window start. 'load_margin': the reserve is no state of charge to keep. The energy between 'min_soc_percentage' and the reserve is added to the load forecast of the windows ahead, spread evenly over each window, so the plan charges for it before a window where that is cheaper than importing later. The cheap hours have to lie before the window start. A window that has begun carries no margin: the plan follows the forecast there and keeps no energy back for that window, so the battery covers the consumption as it comes, also with 'adapter_supports_peak_shaving' (no floor, no import threshold of the reserve). Ahead of a window the plan (load, grid import, costs, state of charge) includes the margin.")), ("examples", Value::List(vec![Value::from("window"), Value::from("load_margin")]))])))
        .field_validator(
            &["grid_export_rates"],
            "validate_and_sort_grid_export_rates",
            before(validate_and_sort_grid_export_rates),
        )
        .field_validator(
            &["soc_value_steps"],
            "_validate_soc_value_steps",
            after(validate_soc_value_steps),
        )
        .field_validator(&["min_soc_deadline_datetime","charge_start_datetime"], "transform_deadline_to_datetime", before(crate::sitetime::to_site_datetime))
        .field_validator(
            &["charge_rates"],
            "validate_and_sort_charge_rates",
            before(validate_and_sort_charge_rates),
        )
        .field_validator(
            &["discharge_rates"],
            "validate_and_sort_discharge_rates",
            before(validate_and_sort_discharge_rates),
        )
        .model_validator("_validate_soc_range", model_after(validate_soc_range));
    computed_fields(builder, &store)
}

/// `BatteriesCommonSettings`, one class per store: the same store returns the same class.
#[must_use]
pub fn batteries_common_settings(store: Arc<dyn BatteryProfileStore>) -> Arc<ModelClass> {
    static CLASSES: ClassRegistry<dyn BatteryProfileStore> = ClassRegistry::new();
    CLASSES.class(&store, || {
        batteries_common_settings_builder("BatteriesCommonSettings", Arc::clone(&store)).build()
    })
}

/// `BatteriesCommonSettings.as_vehicle`: a copy for a vehicle. Without an explicit profile it
/// uses [`VEHICLE_DEFAULT_PROFILE`], which stays unset in the copy, so a partial update of the
/// configuration does not overwrite an existing profile.
#[must_use]
pub fn as_vehicle(model: &ModelInstance) -> ModelInstance {
    let mut vehicle = model.clone();
    let private = vehicle.private.get_or_insert_default();
    let fallback = Value::from(VEHICLE_DEFAULT_PROFILE);
    match private
        .iter_mut()
        .find(|(name, _)| name == FALLBACK_PROFILE_ATTRIBUTE)
    {
        Some((_, profile)) => *profile = fallback,
        None => private.push((FALLBACK_PROFILE_ATTRIBUTE.to_owned(), fallback)),
    }
    if !vehicle
        .fields_set
        .iter()
        .any(|name| name == "battery_profile")
        && let Some((_, profile)) = vehicle
            .dict
            .iter_mut()
            .find(|(name, _)| name == "battery_profile")
    {
        *profile = Value::from(VEHICLE_DEFAULT_PROFILE);
    }
    vehicle
}

/// A computed field of the reference resolution.
fn effective(
    builder: ModelBuilder,
    store: &Arc<dyn BatteryProfileStore>,
    name: &str,
    return_type: Type,
    description: &str,
    value: fn(
        &(
            Option<BatteryOperatingParameters>,
            Option<BatteryFullCharge>,
        ),
    ) -> Value,
) -> ModelBuilder {
    let store = Arc::clone(store);
    builder.try_computed_field(name, return_type, Some(description), move |model| {
        reference_resolution(model, store.as_ref())
            .map(|resolved| value(&resolved))
            .map_err(|error| PyErrorValue {
                class: error.class_name().to_owned(),
                message: error.message().to_owned(),
            })
    })
}

/// A computed measurement key `<device_id><suffix>`.
fn measurement_key(
    builder: ModelBuilder,
    name: &str,
    suffix: &'static str,
    description: &str,
) -> ModelBuilder {
    builder.computed_field(name, Type::Str, Some(description), move |model| {
        Value::from(format!("{}{suffix}", device_id(model)))
    })
}

fn device_id(model: &ModelInstance) -> String {
    field(model, "device_id").str()
}

/// The suffixes of the measurement keys, in the order of `measurement_keys`.
const MEASUREMENT_KEYS: [(&str, &str, &str); 8] = [
    (
        "measurement_key_soc_factor",
        "-soc-factor",
        "Measurement key for SoC as factor of total capacity [0.0 ... 1.0].",
    ),
    (
        "measurement_key_temperature_degc",
        "-temperature-degc",
        "Measurement key for the battery temperature [degC].",
    ),
    (
        "measurement_key_charge_power_w",
        "-charge-power-w",
        "Measurement key for the charge power [W], used to compute the charging efficiency.",
    ),
    (
        "measurement_key_discharge_power_w",
        "-discharge-power-w",
        "Measurement key for the discharge power [W], used for the discharging efficiency.",
    ),
    (
        "measurement_key_power_l1_w",
        "-power-l1-w",
        "Measurement key for L1 power [W].",
    ),
    (
        "measurement_key_power_l2_w",
        "-power-l2-w",
        "Measurement key for L2 power [W].",
    ),
    (
        "measurement_key_power_l3_w",
        "-power-l3-w",
        "Measurement key for L3 power [W].",
    ),
    (
        "measurement_key_power_3_phase_sym_w",
        "-power-3-phase-sym-w",
        "Measurement key for symmetric 3-phase power [W].",
    ),
];

/// `measurement_key_full_charge_completed`.
fn full_charge_completed_key(model: &ModelInstance) -> String {
    match field(model, "full_charge_completed_measurement_key") {
        Value::Str(key) if !key.is_empty() => key.clone(),
        _ => format!("{}-full-charge-completed", device_id(model)),
    }
}

fn optional_float(value: Option<f64>) -> Value {
    value.map_or(Value::None, Value::Float)
}

fn computed_fields(builder: ModelBuilder, store: &Arc<dyn BatteryProfileStore>) -> ModelBuilder {
    let mut builder = effective(
        builder,
        store,
        "effective_nominal_capacity_wh",
        Type::optional(Type::Int),
        "Effective nominal capacity [Wh]: profile adjustment, else profile.\n\nNone if the \
         battery cannot be resolved.",
        |r| {
            r.0.as_ref()
                .map_or(Value::None, |p| Value::Int(p.capacity_wh.clone()))
        },
    );
    builder = effective(
        builder,
        store,
        "effective_max_charge_power_w",
        Type::optional(Type::Float),
        "Maximum charging power [W] at the reference operating point.",
        |r| optional_float(r.0.as_ref().map(|p| p.max_charge_power_w)),
    );
    builder = effective(
        builder,
        store,
        "effective_max_discharge_power_w",
        Type::optional(Type::Float),
        "Maximum discharging power [W] at the reference operating point.",
        |r| optional_float(r.0.as_ref().map(|p| p.max_discharge_power_w)),
    );
    builder = effective(
        builder,
        store,
        "effective_charging_efficiency",
        Type::optional(Type::Float),
        "Charging efficiency [0.01 ... 1.00] at the maximum charge power.",
        |r| optional_float(r.0.as_ref().map(|p| p.charging_efficiency)),
    );
    builder = effective(
        builder,
        store,
        "effective_discharging_efficiency",
        Type::optional(Type::Float),
        "Discharging efficiency [0.01 ... 1.00] at the maximum discharge power.",
        |r| optional_float(r.0.as_ref().map(|p| p.discharging_efficiency)),
    );
    builder = effective(
        builder,
        store,
        "effective_min_soc_percentage",
        Type::optional(Type::Int),
        "Effective minimum SoC [%], within the technical bounds of the profile.",
        |r| {
            r.0.as_ref()
                .map_or(Value::None, |p| Value::from(p.min_soc_percentage))
        },
    );
    builder = effective(
        builder,
        store,
        "effective_max_soc_percentage",
        Type::optional(Type::Int),
        "Effective maximum SoC [%], within the technical bounds of the profile.",
        |r| {
            r.0.as_ref()
                .map_or(Value::None, |p| Value::from(p.max_soc_percentage))
        },
    );
    builder = effective(
        builder,
        store,
        "effective_full_charge_interval_days",
        Type::optional(Type::Float),
        "Maximum days between two full charges [d]: profile adjustment, else \
         profile.\n\nNone if the periodic full charge is disabled.",
        |r| optional_float(r.1.and_then(|full| full.interval_days)),
    );
    builder = effective(
        builder,
        store,
        "effective_full_charge_detect_percentage",
        Type::Int,
        "Measured SoC from which the battery counts as fully charged [%].",
        |r| {
            r.1.map_or(Value::None, |full| Value::from(full.detect_percentage))
        },
    );
    for (name, suffix, description) in MEASUREMENT_KEYS {
        builder = measurement_key(builder, name, suffix, description);
    }
    builder
        .computed_field(
            "measurement_key_full_charge_completed",
            Type::Str,
            Some("Measurement key for the full charge completion counter."),
            |model| Value::from(full_charge_completed_key(model)),
        )
        .computed_field(
            "measurement_keys",
            Type::list(Type::Str),
            Some("All measurement keys for this battery."),
            |model| {
                let id = device_id(model);
                let mut keys: Vec<Value> = MEASUREMENT_KEYS
                    .iter()
                    .map(|(_, suffix, _)| Value::from(format!("{id}{suffix}")))
                    .collect();
                if field(model, "full_charge_completion").as_str_like() == Some("measurement") {
                    keys.push(Value::from(full_charge_completed_key(model)));
                }
                Value::List(keys)
            },
        )
}

/// `_reference_resolution`: the parameters and the full charge policy at the reference
/// operating point, the parameters `None` if the battery cannot be resolved.
///
/// Python caches the result while the settings and the compiled profile are unchanged
/// (`_reference_cache`); the cache does not change a result, the port has none. The full
/// charge is `None` only for an instance whose fields the resolution cannot read
/// (`model_construct` of invalid values).
///
/// # Errors
///
/// What Python lets through: an exception of the store that is no `OSError`, `ValueError`
/// or `BatteryResolutionError`, an exception of the resolution that is no `ValueError`
/// (`OverflowError` of `round()`, `IndexError` of a lookup), and the `ValueError` of
/// `math.floor` of the technical maximum SoC in `resolve_full_charge`. The computed fields
/// raise it, and so the dumps and the repr of the settings.
pub fn reference_resolution(
    model: &ModelInstance,
    store: &dyn BatteryProfileStore,
) -> Result<
    (
        Option<BatteryOperatingParameters>,
        Option<BatteryFullCharge>,
    ),
    BatteryError,
> {
    let Ok(settings) = BatterySettings::from_instance(model) else {
        return Ok((None, None));
    };
    let profile = match load_battery_profile(&settings, store) {
        Ok(profile) => profile,
        Err(error) if error.is_resolution_error() => {
            return resolve_full_charge(&settings, None).map(|full| (None, Some(full)));
        }
        Err(error) => return Err(error),
    };
    let parameters =
        match resolve_nominal_capacity_wh(&settings, profile.as_ref()).and_then(|capacity| {
            resolve_battery_parameters(
                &settings,
                &profile,
                &capacity,
                &BatteryOperatingPoint::default(),
            )
        }) {
            Ok(parameters) => Some(parameters),
            Err(error) if error.is_value_error() => None,
            Err(error) => return Err(error),
        };
    let full_charge = resolve_full_charge(&settings, Some(profile.as_ref()))?;
    Ok((parameters, Some(full_charge)))
}

// ---------------------------------------------------------------------------
// Methods
// ---------------------------------------------------------------------------

/// An exception of the store as the error of the resolution.
fn store_error(error: ProfileError) -> BatteryError {
    crate::batteryresolution::lookup_error(error)
}

/// `_load_battery_profile`: the compiled profile, or an error naming the battery.
fn load_battery_profile(
    settings: &BatterySettings,
    store: &dyn BatteryProfileStore,
) -> Result<Arc<dyn BatteryProfile>, BatteryError> {
    store.get(&settings.battery_profile).map_err(|error| {
        if matches!(
            error.class.as_str(),
            "BatteryResolutionError" | "BatterySocRangeError"
        ) {
            store_error(error)
        } else if error.is_os_or_value_error() {
            BatteryError::Resolution(format!(
                "Battery '{}': battery profile '{}' is not usable: {}",
                settings.device_id, settings.battery_profile, error.message
            ))
        } else {
            store_error(error)
        }
    })
}

/// The power and efficiency fields of the storage parameters
/// (`_storage_power_parameters`).
#[derive(Debug, Clone, PartialEq)]
pub struct StoragePower {
    /// `max_charge_power_w`.
    pub max_charge_power_w: f64,
    /// `max_discharge_power_w`.
    pub max_discharge_power_w: f64,
    /// `charge_power_limit_w_by_soc`, `None` without power curves.
    pub charge_power_limit_w_by_soc: Option<Vec<f64>>,
    /// `discharge_power_limit_w_by_soc`.
    pub discharge_power_limit_w_by_soc: Option<Vec<f64>>,
    /// `charging_efficiency_curve`.
    pub charging_efficiency_curve: Option<Vec<(f64, f64)>>,
    /// `discharging_efficiency_curve`.
    pub discharging_efficiency_curve: Option<Vec<(f64, f64)>>,
}

/// A validated `BatteriesCommonSettings` instance with the profile store of its methods.
///
/// Python logs some problems with `logger.error` and `logger.warning`; the port appends
/// these messages to the `errors` and `warnings` arguments.
#[derive(Clone)]
pub struct BatteryDevice {
    /// The fields the resolution reads.
    pub settings: BatterySettings,
    /// `levelized_cost_of_storage_amt_kwh`.
    pub levelized_cost_of_storage_amt_kwh: f64,
    /// `min_charge_power_w`.
    pub min_charge_power_w: Option<f64>,
    /// `str(min_charge_power_w)`: the default is an int, a validated value a float.
    min_charge_power_text: String,
    /// `charge_rates`.
    pub charge_rates: Option<Vec<f64>>,
    /// `charge_power_step_w`.
    pub charge_power_step_w: Option<f64>,
    /// `adapter_supports_peak_shaving`.
    pub adapter_supports_peak_shaving: bool,
    store: Arc<dyn BatteryProfileStore>,
}

/// The floats of a list field, `None` for `None`.
fn float_list(value: &Value) -> Option<Vec<f64>> {
    match value {
        Value::List(items) | Value::Tuple(items) => Some(
            items
                .iter()
                .map(|item| float_of(item).unwrap_or(f64::NAN))
                .collect(),
        ),
        _ => None,
    }
}

impl BatteryDevice {
    /// The device of a validated instance.
    ///
    /// # Errors
    ///
    /// See [`BatterySettings::from_instance`].
    pub fn new(
        model: &ModelInstance,
        store: Arc<dyn BatteryProfileStore>,
    ) -> Result<Self, BatteryError> {
        Ok(Self {
            settings: BatterySettings::from_instance(model)?,
            levelized_cost_of_storage_amt_kwh: float_of(field(
                model,
                "levelized_cost_of_storage_amt_kwh",
            ))
            .unwrap_or(0.0),
            min_charge_power_w: float_of(field(model, "min_charge_power_w")),
            min_charge_power_text: field(model, "min_charge_power_w").str(),
            charge_rates: float_list(field(model, "charge_rates")),
            charge_power_step_w: float_of(field(model, "charge_power_step_w")),
            adapter_supports_peak_shaving: matches!(
                field(model, "adapter_supports_peak_shaving"),
                Value::Bool(true)
            ),
            store,
        })
    }

    fn error(&self, reason: &str) -> BatteryError {
        BatteryError::Resolution(format!("Battery '{}': {reason}", self.settings.device_id))
    }

    /// `get_battery_profile`: the compiled profile of `battery_profile`.
    ///
    /// # Errors
    ///
    /// The exception of the store.
    pub fn get_battery_profile(&self) -> Result<Arc<dyn BatteryProfile>, ProfileError> {
        self.store.get(&self.settings.battery_profile)
    }

    /// `_load_battery_profile`.
    ///
    /// # Errors
    ///
    /// `BatteryResolutionError` for a profile that does not exist, cannot be read or is
    /// invalid; another exception of the store as it is.
    pub fn load_battery_profile(&self) -> Result<Arc<dyn BatteryProfile>, BatteryError> {
        load_battery_profile(&self.settings, self.store.as_ref())
    }

    /// `resolve_power_curves`: the profile over the whole SoC range at the temperature of
    /// the snapshot. A direction the profile inhibits there has 0 W at every SoC.
    ///
    /// # Errors
    ///
    /// `BatteryResolutionError` if the profile cannot be loaded or its limits cannot be
    /// converted to power.
    pub fn resolve_power_curves(
        &self,
        operating_parameters: &BatteryOperatingParameters,
    ) -> Result<BatteryPowerCurves, BatteryError> {
        let profile = self.load_battery_profile()?;
        self.power_curves(operating_parameters, profile.as_ref())
    }

    /// `_power_curves`.
    fn power_curves(
        &self,
        operating_parameters: &BatteryOperatingParameters,
        profile: &dyn BatteryProfile,
    ) -> Result<BatteryPowerCurves, BatteryError> {
        resolve_battery_power_curves(
            &self.settings,
            profile,
            &operating_parameters.capacity_wh,
            operating_parameters.temperature_degc,
        )
        .map_err(|error| {
            if !error.is_resolution_error() && error.is_value_error() {
                self.error(error.message())
            } else {
                error
            }
        })
    }

    /// `_storage_snapshot`: the snapshot to convert and its profile, loading the profile
    /// once.
    ///
    /// # Errors
    ///
    /// `ValueError` without profile tables and without snapshot; see
    /// [`Self::resolve_operating_parameters`] without snapshot.
    pub fn storage_snapshot(
        &self,
        operating_parameters: Option<&BatteryOperatingParameters>,
        use_profile_tables: bool,
    ) -> Result<(BatteryOperatingParameters, Option<Arc<dyn BatteryProfile>>), BatteryError> {
        if !use_profile_tables {
            return match operating_parameters {
                None => Err(BatteryError::Value(
                    "Converting without profile tables requires a resolved snapshot.".into(),
                )),
                Some(parameters) => Ok((parameters.clone(), None)),
            };
        }
        if let Some(parameters) = operating_parameters {
            return Ok((parameters.clone(), parameters.profile.clone()));
        }
        let profile = self.load_battery_profile()?;
        let capacity_wh = resolve_nominal_capacity_wh(&self.settings, profile.as_ref())?;
        let parameters = resolve_battery_parameters(
            &self.settings,
            &profile,
            &capacity_wh,
            &BatteryOperatingPoint::default(),
        )?;
        Ok((parameters, Some(profile)))
    }

    /// `_storage_power_parameters`: with power curves of the profile the highest powers
    /// over SoC and the tables, else the powers of the snapshot. A failed evaluation of the
    /// profile is logged (`errors`), not raised.
    ///
    /// # Errors
    ///
    /// An exception of the evaluation that is no `BatteryResolutionError`.
    pub fn storage_power_parameters(
        &self,
        parameters: &BatteryOperatingParameters,
        profile: Option<&Arc<dyn BatteryProfile>>,
        errors: &mut Vec<String>,
    ) -> Result<StoragePower, BatteryError> {
        let mut curves = None;
        let mut scales = false;
        if let Some(profile) = profile {
            match self.power_curves(parameters, profile.as_ref()) {
                Ok(found) => {
                    curves = Some(found);
                    scales = profile.scale_efficiency_curves();
                }
                Err(error) if error.is_resolution_error() => {
                    let message = format!(
                        "{error} Using the powers at the operating point without power tables."
                    );
                    eos_log::error!(MODULE, "{message}");
                    errors.push(message);
                }
                Err(error) => return Err(error),
            }
        }
        let Some(curves) = curves else {
            return Ok(StoragePower {
                max_charge_power_w: parameters.max_charge_power_w,
                max_discharge_power_w: parameters.max_discharge_power_w,
                charge_power_limit_w_by_soc: None,
                discharge_power_limit_w_by_soc: None,
                charging_efficiency_curve: None,
                discharging_efficiency_curve: None,
            });
        };
        // A single efficiency replaces the curve, unless the profile scales it.
        let replaced = |value: Option<f64>| !scales && value.is_some_and(|value| value != 0.0);
        let adjustment = &self.settings.adjustment;
        Ok(StoragePower {
            max_charge_power_w: curves.max_charge_power_w,
            max_discharge_power_w: curves.max_discharge_power_w,
            charge_power_limit_w_by_soc: Some(curves.charge_power_limit_w_by_soc),
            discharge_power_limit_w_by_soc: Some(curves.discharge_power_limit_w_by_soc),
            charging_efficiency_curve: if replaced(adjustment.charge_efficiency) {
                None
            } else {
                curves.charging_efficiency_curve
            },
            discharging_efficiency_curve: if replaced(adjustment.discharge_efficiency) {
                None
            } else {
                curves.discharging_efficiency_curve
            },
        })
    }

    /// The measurement keys of the operating point.
    #[must_use]
    pub fn measurement_keys(&self) -> BatteryMeasurementKeys {
        BatteryMeasurementKeys::of_device(&self.settings.device_id)
    }

    /// `measure_operating_point`: the operating point from the measurements.
    pub fn measure_operating_point(
        &self,
        source: &dyn MeasurementSource,
        warnings: &mut Vec<String>,
    ) -> BatteryOperatingPoint {
        measure_operating_point(&self.measurement_keys(), source, warnings)
    }

    /// `resolve_nominal_capacity_wh`: the effective nominal capacity \[Wh\].
    ///
    /// # Errors
    ///
    /// `BatteryResolutionError` if the profile cannot be loaded, or it is generic and the
    /// profile adjustment provides no capacity.
    pub fn resolve_nominal_capacity_wh(&self) -> Result<Int, BatteryError> {
        let profile = self.load_battery_profile()?;
        resolve_nominal_capacity_wh(&self.settings, profile.as_ref())
    }

    /// `resolve_operating_parameters`: the effective parameters at an operating point,
    /// the reference operating point for `None`.
    ///
    /// # Errors
    ///
    /// `BatteryResolutionError` if the profile cannot be loaded, provides no capacity, or
    /// the technical SoC bounds leave an empty SoC range.
    pub fn resolve_operating_parameters(
        &self,
        operating_point: Option<BatteryOperatingPoint>,
    ) -> Result<BatteryOperatingParameters, BatteryError> {
        let operating_point = operating_point.unwrap_or_default();
        let profile = self.load_battery_profile()?;
        let capacity_wh = resolve_nominal_capacity_wh(&self.settings, profile.as_ref())?;
        resolve_battery_parameters(&self.settings, &profile, &capacity_wh, &operating_point)
    }

    /// `resolve_current_operating_parameters`: the parameters at the measured operating
    /// point.
    ///
    /// # Errors
    ///
    /// See [`Self::resolve_operating_parameters`].
    pub fn resolve_current_operating_parameters(
        &self,
        source: &dyn MeasurementSource,
        warnings: &mut Vec<String>,
    ) -> Result<BatteryOperatingParameters, BatteryError> {
        let operating_point = self.measure_operating_point(source, warnings);
        self.resolve_operating_parameters(Some(operating_point))
    }

    /// `_load_generic_battery_profile`: the packaged generic profile that replaces an
    /// unusable one.
    fn load_generic_battery_profile(&self) -> Result<Arc<dyn BatteryProfile>, BatteryError> {
        let fallback = &self.settings.fallback_profile;
        self.store.get(fallback).map_err(|error| {
            let resolution = matches!(
                error.class.as_str(),
                "BatteryResolutionError" | "BatterySocRangeError"
            );
            if resolution || error.is_os_or_value_error() {
                self.error(&format!(
                    "generic battery profile '{fallback}' is not usable: {}",
                    error.message
                ))
            } else {
                store_error(error)
            }
        })
    }

    /// `_resolve_with_profile_or_defaults`: resolve with a loaded profile, with a default
    /// for the capacity.
    fn resolve_with_profile_or_defaults(
        &self,
        profile: &Arc<dyn BatteryProfile>,
        operating_point: &BatteryOperatingPoint,
        problems: &mut Vec<String>,
        defaults: &mut Vec<String>,
        technical_soc_range: bool,
    ) -> Result<BatteryOperatingParameters, BatteryError> {
        let capacity_wh = match resolve_nominal_capacity_wh(&self.settings, profile.as_ref()) {
            Ok(capacity_wh) => capacity_wh,
            Err(error) if error.is_resolution_error() => {
                problems.push(error.message().to_owned());
                defaults.push(format!(
                    "nominal capacity {BATTERY_FALLBACK_CAPACITY_WH} Wh"
                ));
                Int::Small(BATTERY_FALLBACK_CAPACITY_WH)
            }
            Err(error) => return Err(error),
        };
        match resolve_battery_parameters(&self.settings, profile, &capacity_wh, operating_point) {
            Err(BatteryError::SocRange(message)) => {
                if !technical_soc_range
                    || profile.technical_max_soc_percent() > self.settings.max_soc_percentage as f64
                {
                    return Err(BatteryError::SocRange(message));
                }
                problems.push(message);
                let mut full_range = self.settings.clone();
                full_range.min_soc_percentage = 0;
                full_range.max_soc_percentage = 100;
                let parameters = resolve_battery_parameters(
                    &full_range,
                    profile,
                    &capacity_wh,
                    operating_point,
                )?;
                defaults.push(format!(
                    "SoC range {} ... {} % (technical bounds of the profile)",
                    parameters.min_soc_percentage, parameters.max_soc_percentage
                ));
                Ok(parameters)
            }
            other => other,
        }
    }

    /// `resolve_operating_parameters_or_defaults`: the parameters for the optimization, with
    /// defaults for configuration errors; `(parameters, use_profile_tables)`. With `report`,
    /// the message Python logs with `logger.error` is logged and appended to `errors`.
    ///
    /// # Errors
    ///
    /// `BatterySocRangeError` for an empty SoC range that is not replaced; an exception of
    /// the store or the profile that is no `BatteryResolutionError`.
    pub fn resolve_operating_parameters_or_defaults(
        &self,
        operating_point: Option<BatteryOperatingPoint>,
        report: bool,
        technical_soc_range: bool,
        errors: &mut Vec<String>,
    ) -> Result<(BatteryOperatingParameters, bool), BatteryError> {
        resolve_soc_range(&self.settings, None)?;
        let operating_point = operating_point.unwrap_or_default();
        let mut problems: Vec<String> = Vec::new();
        let mut defaults: Vec<String> = Vec::new();
        let mut parameters: Option<BatteryOperatingParameters> = None;
        let mut use_profile_tables = true;
        let attempt = self.load_battery_profile().and_then(|profile| {
            self.resolve_with_profile_or_defaults(
                &profile,
                &operating_point,
                &mut problems,
                &mut defaults,
                technical_soc_range,
            )
        });
        match attempt {
            Ok(found) => parameters = Some(found),
            Err(error @ BatteryError::SocRange(_)) => return Err(error),
            Err(BatteryError::Resolution(message)) => {
                defaults.clear();
                problems.push(message);
            }
            Err(error) => return Err(error),
        }
        let fallback = &self.settings.fallback_profile;
        if parameters.is_none() && self.settings.battery_profile != *fallback {
            let mut generic_defaults = vec![format!("battery profile '{fallback}'")];
            let attempt = self.load_generic_battery_profile().and_then(|profile| {
                self.resolve_with_profile_or_defaults(
                    &profile,
                    &operating_point,
                    &mut problems,
                    &mut generic_defaults,
                    technical_soc_range,
                )
            });
            match attempt {
                Ok(found) => {
                    parameters = Some(found);
                    defaults.extend(generic_defaults);
                }
                Err(error @ BatteryError::SocRange(_)) => return Err(error),
                Err(BatteryError::Resolution(message)) => problems.push(message),
                Err(error) => return Err(error),
            }
        }
        let parameters = match parameters {
            Some(parameters) => parameters,
            None => {
                let (parameters, without_profile) =
                    resolve_battery_parameters_without_profile(&self.settings, &operating_point);
                defaults = without_profile;
                use_profile_tables = false;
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
        Ok((parameters, use_profile_tables))
    }

    /// `resolve_current_operating_parameters_or_defaults`: like
    /// [`Self::resolve_operating_parameters_or_defaults`] at the measured operating point.
    ///
    /// # Errors
    ///
    /// See there.
    pub fn resolve_current_operating_parameters_or_defaults(
        &self,
        source: &dyn MeasurementSource,
        report: bool,
        technical_soc_range: bool,
        warnings: &mut Vec<String>,
        errors: &mut Vec<String>,
    ) -> Result<(BatteryOperatingParameters, bool), BatteryError> {
        let operating_point = self.measure_operating_point(source, warnings);
        self.resolve_operating_parameters_or_defaults(
            Some(operating_point),
            report,
            technical_soc_range,
            errors,
        )
    }

    /// `uses_profile`: whether this battery uses the profile of the kind and name.
    #[must_use]
    pub fn uses_profile(&self, kind: &str, name: &str) -> bool {
        kind == BATTERY_PROFILE_KIND && name == self.settings.battery_profile
    }

    /// `check_profile`: `(errors, warnings)` of resolving the battery at the reference
    /// operating point.
    ///
    /// # Errors
    ///
    /// An exception that is no `ValueError` (Python lets it through).
    pub fn check_profile(&self) -> Result<(Vec<String>, Vec<String>), BatteryError> {
        let attempt = (|| {
            let profile = self.load_battery_profile()?;
            let capacity_wh = resolve_nominal_capacity_wh(&self.settings, profile.as_ref())?;
            let reference = resolve_battery_parameters(
                &self.settings,
                &profile,
                &capacity_wh,
                &BatteryOperatingPoint::default(),
            )?;
            let peaks = profile_peak_power_w(
                profile.as_ref(),
                &capacity_wh,
                BatteryOperatingPoint::default().temperature_degc,
            )?;
            Ok::<_, BatteryError>((profile, reference, peaks))
        })();
        let (profile, reference, (peak_charge_w, peak_discharge_w)) = match attempt {
            Ok(found) => found,
            Err(error) if error.is_value_error() => {
                return Ok((vec![error.message().to_owned()], Vec::new()));
            }
            Err(error) => return Err(error),
        };
        let settings = &self.settings;
        if reference.max_charge_power_w <= 0.0 {
            return Ok((
                vec![format!(
                    "Battery '{}': battery profile '{}' allows no charging at the reference \
                     operating point ({} degC / {} % SoC).",
                    settings.device_id,
                    settings.battery_profile,
                    float_str(reference.temperature_degc),
                    float_str(reference.soc_factor * 100.0)
                )],
                Vec::new(),
            ));
        }
        let mut warnings: Vec<String> = Vec::new();
        for (name, limit_w, peak_w) in [
            (
                "max_charge_power_w",
                settings.adjustment.max_charge_power_w,
                peak_charge_w,
            ),
            (
                "max_discharge_power_w",
                settings.adjustment.max_discharge_power_w,
                peak_discharge_w,
            ),
        ] {
            if let Some(limit_w) = limit_w
                && limit_w > peak_w
            {
                warnings.push(format!(
                    "Battery '{}': 'profile_adjustment.{name}' {} W is above the {} W of \
                     battery profile '{}' and has no effect; the profile value applies.",
                    settings.device_id,
                    float_str(limit_w),
                    float_str(peak_w),
                    settings.battery_profile
                ));
            }
        }
        // Power and tolerance as in `to_storage_params`. The curves were evaluated above for
        // the reference already, so there is no message of a failed evaluation to pass on.
        let power_w = self
            .storage_power_parameters(&reference, Some(&profile), &mut Vec::new())?
            .max_charge_power_w;
        let highest_rate = self
            .charge_rates
            .as_deref()
            .and_then(|rates| rates.iter().copied().reduce(eos_numeric::py::max))
            .unwrap_or(1.0);
        let highest_w = highest_rate * power_w;
        if let Some(least_w) = self.min_charge_power_w
            && 0.0 < highest_w
            && highest_w < least_w - 1e-6
        {
            warnings.push(format!(
                "Battery '{}': 'min_charge_power_w' {} W is above the {highest_w:.1} W of its \
                 highest charge level; it is never charged at a planned level, e.g. from the grid.",
                settings.device_id, self.min_charge_power_text,
            ));
        }
        Ok((Vec::new(), warnings))
    }

    /// `resolve_full_charge` (method): the full charge policy, without profile if it is not
    /// usable.
    ///
    /// # Errors
    ///
    /// An exception of the store that is no `BatteryResolutionError`, or of `math.floor` of
    /// the technical maximum SoC of the profile.
    pub fn resolve_full_charge(&self) -> Result<BatteryFullCharge, BatteryError> {
        let profile = match self.load_battery_profile() {
            Ok(profile) => Some(profile),
            Err(error) if error.is_resolution_error() => None,
            Err(error) => return Err(error),
        };
        resolve_full_charge(&self.settings, profile.as_deref())
    }

    /// `to_storage_params`: the storage parameters of the optimizer. A failed evaluation of
    /// the profile tables is appended to `errors` (Python: `logger.error`).
    ///
    /// # Errors
    ///
    /// See [`Self::storage_snapshot`] and [`Self::storage_power_parameters`].
    pub fn to_storage_params(
        &self,
        operating_parameters: Option<&BatteryOperatingParameters>,
        use_profile_tables: bool,
        initial_soc_percentage: f64,
        is_vehicle: bool,
        errors: &mut Vec<String>,
    ) -> Result<StorageParams, BatteryError> {
        let (parameters, profile) =
            self.storage_snapshot(operating_parameters, use_profile_tables)?;
        let power = self.storage_power_parameters(&parameters, profile.as_ref(), errors)?;
        let rates = match &self.charge_rates {
            Some(rates) if !rates.is_empty() => unique(&FloatArray::from_vec(rates.clone())),
            _ => DEFAULT_CHARGE_RATES.to_vec(),
        };
        // Levels the device cannot run are no choice of the plan; 0 (no charging) stays.
        let least_w = self.min_charge_power_w.unwrap_or(0.0);
        let max_charge_w = power.max_charge_power_w;
        let mut rates: Vec<f64> = rates
            .into_iter()
            .filter(|rate| {
                *rate == 0.0 || (max_charge_w > 0.0 && rate * max_charge_w >= least_w - 1e-6)
            })
            .collect();
        if rates.is_empty() {
            rates.push(0.0);
        }
        let capacity_wh = int_to_float(&parameters.capacity_wh)?;
        Ok(StorageParams {
            capacity_wh,
            initial_soc_pct: initial_soc_percentage,
            min_soc_pct: if is_vehicle {
                0.0
            } else {
                parameters.min_soc_percentage as f64
            },
            max_soc_pct: parameters.max_soc_percentage as f64,
            charging_efficiency: parameters.charging_efficiency,
            discharging_efficiency: parameters.discharging_efficiency,
            max_charge_power_w: power.max_charge_power_w,
            max_discharge_power_w: power.max_discharge_power_w,
            lcos_per_kwh: if is_vehicle {
                0.0
            } else {
                self.levelized_cost_of_storage_amt_kwh
            },
            charge_rates: rates,
            peak_shaving: self.adapter_supports_peak_shaving && !is_vehicle,
            charge_power_step_w: self.charge_power_step_w,
            charge_power_limit_w_by_soc: power.charge_power_limit_w_by_soc,
            discharge_power_limit_w_by_soc: power.discharge_power_limit_w_by_soc,
            charging_efficiency_curve: power.charging_efficiency_curve,
            discharging_efficiency_curve: power.discharging_efficiency_curve,
            is_vehicle,
            ..StorageParams::new(capacity_wh)
        })
    }
}
