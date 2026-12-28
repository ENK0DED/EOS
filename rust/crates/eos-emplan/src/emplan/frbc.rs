//! The Fill Rate Based Control (FRBC) classes of `core/emplan.py`.

use std::sync::Arc;

use eos_coremodel::pydantic::pydantic_base_model;
use eos_pydantic::schema::{Field, FieldValidatorFn, Type};
use eos_pydantic::validate::{FnError, Info};
use eos_pydantic::value::Value;

use super::instruction::instruction_model;
use super::values::{energy_measurement, number_range, power_range, timer, transition};
use super::{date_time, duration, literal, model_class, none, required, schema_extra};

model_class!(
    /// `core/emplan.py:FRBCOperationModeElement`: Element of an FRBC Operation Mode with properties dependent on fill level.
    frbc_operation_mode_element,
    pydantic_base_model("FRBCOperationModeElement")
        .field(
            "fill_level_range",
            Type::Model(number_range().clone()),
            required("Fill level range for this element."),
        )
        .field(
            "fill_rate",
            Type::Model(number_range().clone()),
            required("Change in fill level per second for this mode."),
        )
        .field(
            "power_ranges",
            Type::list(Type::Model(power_range().clone())),
            required("Power produced/consumed per commodity."),
        )
        .field(
            "running_costs",
            Type::optional(Type::Model(number_range().clone())),
            none("Additional costs per second (excluding commodity cost)."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCOperationMode`: Operation Mode for Fill Rate Based Control (FRBC).
    frbc_operation_mode,
    pydantic_base_model("FRBCOperationMode")
        .field(
            "id",
            Type::Str,
            required("Unique ID of the operation mode within the actuator."),
        )
        .field(
            "diagnostic_label",
            Type::optional(Type::Str),
            none("Human-readable label for diagnostics."),
        )
        .field(
            "elements",
            Type::list(Type::Model(frbc_operation_mode_element().clone())),
            required("Properties of the mode depending on fill level."),
        )
        .field(
            "abnormal_condition_only",
            Type::Bool,
            required("True if mode is for abnormal conditions only."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCActuatorStatus`: Current status of an FRBC Actuator.
    frbc_actuator_status,
    pydantic_base_model("FRBCActuatorStatus")
        .field(
            "type",
            literal("FRBCActuatorStatus"),
            Field::default(Value::from("FRBCActuatorStatus")),
        )
        .field(
            "active_operation_mode_id",
            Type::Str,
            required("Currently active operation mode ID."),
        )
        .field(
            "operation_mode_factor",
            Type::Float,
            required("Factor with which the mode is configured (0 to 1).").ge(0_i64).le(1_i64),
        )
        .field(
            "previous_operation_mode_id",
            Type::optional(Type::Str),
            none("Previously active operation mode ID."),
        )
        .field(
            "transition_timestamp",
            Type::optional(date_time()),
            none("Timestamp of the last transition between modes."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCActuatorDefinition`: Definition of an Actuator for Fill Rate Based Control (FRBC).
    frbc_actuator_definition,
    pydantic_base_model("FRBCActuatorDefinition")
        .field(
            "id",
            Type::Str,
            required("Unique actuator ID within the ResourceManager session."),
        )
        .field(
            "diagnostic_label",
            Type::optional(Type::Str),
            none("Human-readable actuator description for diagnostics."),
        )
        .field(
            "supported_commodities",
            Type::list(Type::Str),
            required("List of supported commodity IDs."),
        )
        .field(
            "operation_modes",
            Type::list(Type::Model(frbc_operation_mode().clone())),
            required("Operation modes provided by this actuator."),
        )
        .field(
            "transitions",
            Type::list(Type::Model(transition().clone())),
            required("Allowed transitions between operation modes."),
        )
        .field(
            "timers",
            Type::list(Type::Model(timer().clone())),
            required("Timers associated with this actuator."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCActuatorDescription`: Description of an Actuator for Fill Rate Based Control (FRBC).
    frbc_actuator_description,
    pydantic_base_model("FRBCActuatorDescription")
        .subclass_of(frbc_actuator_definition())
        .field(
            "id",
            Type::Str,
            required("Unique actuator ID within the ResourceManager session."),
        )
        .field(
            "diagnostic_label",
            Type::optional(Type::Str),
            none("Human-readable actuator description for diagnostics."),
        )
        .field(
            "supported_commodities",
            Type::list(Type::Str),
            required("List of supported commodity IDs."),
        )
        .field(
            "operation_modes",
            Type::list(Type::Model(frbc_operation_mode().clone())),
            required("Operation modes provided by this actuator."),
        )
        .field(
            "transitions",
            Type::list(Type::Model(transition().clone())),
            required("Allowed transitions between operation modes."),
        )
        .field(
            "timers",
            Type::list(Type::Model(timer().clone())),
            required("Timers associated with this actuator."),
        )
        .field(
            "status",
            Type::Model(frbc_actuator_status().clone()),
            required("Current status of the actuator."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCEnergyStatus`: Energy status of an FRBC storage.
    frbc_energy_status,
    pydantic_base_model("FRBCEnergyStatus")
        .field(
            "type",
            literal("FRBCEnergyStatus"),
            Field::default(Value::from("FRBCEnergyStatus")),
        )
        .field(
            "import_total",
            Type::optional(Type::Model(energy_measurement().clone())),
            none("Total cumulative imported energy from the energy meter start."),
        )
        .field(
            "export_total",
            Type::optional(Type::Model(energy_measurement().clone())),
            none("Total cumulative exported energy from the energy meter start."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCStorageStatus`: Current status of an FRBC Storage.
    frbc_storage_status,
    pydantic_base_model("FRBCStorageStatus")
        .field(
            "type",
            literal("FRBCStorageStatus"),
            Field::default(Value::from("FRBCStorageStatus")),
        )
        .field(
            "present_fill_level",
            Type::Float,
            required("Current fill level of the storage."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCTimerStatus`: Current status of an FRBC Timer.
    frbc_timer_status,
    pydantic_base_model("FRBCTimerStatus")
        .field(
            "type",
            literal("FRBCTimerStatus"),
            Field::default(Value::from("FRBCTimerStatus")),
        )
        .field(
            "actuator_id",
            Type::Str,
            required("ID of the actuator the timer belongs to."),
        )
        .field(
            "timer_id",
            Type::Str,
            required("ID of the timer this status refers to."),
        )
        .field(
            "finished_at",
            date_time(),
            required("Indicates when the Timer will be finished. If the DateTime is in the future, the timer is not yet finished. If the DateTime is in the past, the timer is finished. If the timer was never started, the value can be an arbitrary DateTimeStamp in the past."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCLeakageBehaviourElement`: Element of the leakage behavior for an FRBC Storage.
    frbc_leakage_behaviour_element,
    pydantic_base_model("FRBCLeakageBehaviourElement")
        .field(
            "fill_level_range",
            Type::Model(number_range().clone()),
            required("Applicable fill level range for this element."),
        )
        .field(
            "leakage_rate",
            Type::Float,
            required("Rate of fill level decrease per second due to leakage."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCLeakageBehaviour`: Complete leakage behavior model for an FRBC Storage.
    frbc_leakage_behaviour,
    pydantic_base_model("FRBCLeakageBehaviour")
        .field(
            "valid_from",
            date_time(),
            required("Start of validity for this leakage behaviour."),
        )
        .field(
            "elements",
            Type::list(Type::Model(frbc_leakage_behaviour_element().clone())),
            required("Contiguous elements modeling leakage."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCUsageForecastElement`: Element of a usage forecast for an FRBC Storage.
    frbc_usage_forecast_element,
    pydantic_base_model("FRBCUsageForecastElement")
        .field(
            "duration",
            duration(),
            required("How long the given usage rate is valid."),
        )
        .field(
            "usage_rate_upper_limit",
            Type::optional(Type::Float),
            none("100% probability upper limit."),
        )
        .field(
            "usage_rate_upper_95PPR",
            Type::optional(Type::Float),
            none("95% probability upper limit."),
        )
        .field(
            "usage_rate_upper_68PPR",
            Type::optional(Type::Float),
            none("68% probability upper limit."),
        )
        .field(
            "usage_rate_expected",
            Type::Float,
            required("Most likely usage rate."),
        )
        .field(
            "usage_rate_lower_68PPR",
            Type::optional(Type::Float),
            none("68% probability lower limit."),
        )
        .field(
            "usage_rate_lower_95PPR",
            Type::optional(Type::Float),
            none("95% probability lower limit."),
        )
        .field(
            "usage_rate_lower_limit",
            Type::optional(Type::Float),
            none("100% probability lower limit."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCUsageForecast`: Complete usage forecast for an FRBC Storage.
    frbc_usage_forecast,
    pydantic_base_model("FRBCUsageForecast")
        .field(
            "start_time",
            date_time(),
            required("Start time of the forecast."),
        )
        .field(
            "elements",
            Type::list(Type::Model(frbc_usage_forecast_element().clone())),
            required("Chronological forecast profile elements."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCFillLevelTargetProfileElement`: Element of a fill level target profile for an FRBC Storage.
    frbc_fill_level_target_profile_element,
    pydantic_base_model("FRBCFillLevelTargetProfileElement")
        .field(
            "duration",
            duration(),
            required("Duration this target applies for."),
        )
        .field(
            "fill_level_range",
            Type::Model(number_range().clone()),
            required("Target fill level range for the duration."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCFillLevelTargetProfile`: Complete fill level target profile for an FRBC Storage.
    frbc_fill_level_target_profile,
    pydantic_base_model("FRBCFillLevelTargetProfile")
        .field(
            "start_time",
            date_time(),
            required("Start time of the fill level target profile."),
        )
        .field(
            "elements",
            Type::list(Type::Model(frbc_fill_level_target_profile_element().clone())),
            required("Chronological list of target ranges."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCStorageDefinition`: Definition of a Storage for Fill Rate Based Control (FRBC).
    frbc_storage_definition,
    pydantic_base_model("FRBCStorageDefinition")
        .field(
            "diagnostic_label",
            Type::optional(Type::Str),
            none("Diagnostic description of the storage."),
        )
        .field(
            "fill_level_label",
            Type::optional(Type::Str),
            none("Description of fill level units (e.g. °C, %)."),
        )
        .field(
            "fill_level_range",
            Type::Model(number_range().clone()),
            required("Range in which fill level should remain."),
        )
        .field(
            "leakage_behaviour",
            Type::optional(Type::Model(frbc_leakage_behaviour().clone())),
            none("Details of buffer leakage behaviour."),
        )
);

model_class!(
    /// `core/emplan.py:FRBCStorageDescription`: Description of a Storage for Fill Rate Based Control (FRBC).
    frbc_storage_description,
    pydantic_base_model("FRBCStorageDescription")
        .subclass_of(frbc_storage_definition())
        .field(
            "diagnostic_label",
            Type::optional(Type::Str),
            none("Diagnostic description of the storage."),
        )
        .field(
            "fill_level_label",
            Type::optional(Type::Str),
            none("Description of fill level units (e.g. °C, %)."),
        )
        .field(
            "fill_level_range",
            Type::Model(number_range().clone()),
            required("Range in which fill level should remain."),
        )
        .field(
            "leakage_behaviour",
            Type::optional(Type::Model(frbc_leakage_behaviour().clone())),
            none("Details of buffer leakage behaviour."),
        )
        .field(
            "status",
            Type::Model(frbc_storage_status().clone()),
            required("Current storage status."),
        )
        .field(
            "provides_leakage_behaviour",
            Type::Bool,
            required("True if leakage behaviour can be provided."),
        )
        .field(
            "provides_fill_level_target_profile",
            Type::Bool,
            required("True if fill level target profile can be provided."),
        )
        .field(
            "provides_usage_forecast",
            Type::Bool,
            required("True if usage forecast can be provided."),
        )
);

const PEAK_SHAVING: &str = "Grid import power [W] the site should not exceed while this instruction is active: the grid import limit, or inside a reserve window of the battery the import the plan expects (not while the plan charges it from the grid or holds a full charge), whichever is lower. Charging from the grid is reduced to stay within it, and where the operation mode holds the battery, the battery still discharges to cover the import above it (threshold peak shaving). Where the mode already discharges for the local load, it changes nothing. None means no threshold.";

const PV_CHARGE_LIMIT: &str = "Power [W] the battery charges with from PV surplus at most while this instruction is active; the rest of the surplus is fed in. The rated charge power means no limit. None means that the adapter of the battery applies no limit.";

/// `FRBCInstruction._reject_bool_power`: a boolean is no power (`False` would read as a
/// limit of 0 W).
fn reject_bool_power(value: &Value, _info: &Info) -> Result<Value, FnError> {
    if matches!(value, Value::Bool(_)) {
        return Err(FnError::Value(
            "The limit is a power in watts, not a boolean.".to_owned(),
        ));
    }
    Ok(value.clone())
}

model_class!(
    /// `core/emplan.py:FRBCInstruction`: Instruction for Fill Rate Based Control (FRBC).
    frbc_instruction,
    instruction_model("FRBCInstruction")
        .field(
            "type",
            literal("FRBCInstruction"),
            Field::default(Value::from("FRBCInstruction")),
        )
        .field(
            "actuator_id",
            Type::Str,
            required("ID of the actuator this instruction belongs to."),
        )
        .field(
            "operation_mode_id",
            Type::Str,
            required("ID of the operation mode to activate."),
        )
        .field(
            "operation_mode_factor",
            Type::Float,
            required("Factor for the operation mode configuration (0 to 1).")
                .ge(0_i64)
                .le(1_i64),
        )
        .field(
            "peak_shaving_threshold_w",
            Type::optional(Type::Float),
            Field::default(Value::None)
                .ge(0_i64)
                .allow_inf_nan(false)
                .json_schema_extra(schema_extra(vec![
                    ("description", Value::from(PEAK_SHAVING)),
                    ("examples", Value::List(vec![Value::None, Value::from(8000_i64)])),
                ])),
        )
        .field(
            "pv_charge_limit_w",
            Type::optional(Type::Float),
            Field::default(Value::None)
                .ge(0_i64)
                .allow_inf_nan(false)
                .json_schema_extra(schema_extra(vec![
                    ("description", Value::from(PV_CHARGE_LIMIT)),
                    ("examples", Value::List(vec![Value::None, Value::from(2500_i64)])),
                ])),
        )
        .field_validator(
            &["peak_shaving_threshold_w", "pv_charge_limit_w"],
            "_reject_bool_power",
            FieldValidatorFn::Before(Arc::new(reject_bool_power)),
        )
);

model_class!(
    /// `core/emplan.py:FRBCSystemDescription`: Complete system description for Fill Rate Based Control (FRBC).
    frbc_system_description,
    pydantic_base_model("FRBCSystemDescription")
        .field(
            "valid_from",
            date_time(),
            required("Time this system description becomes valid."),
        )
        .field(
            "actuators",
            Type::list(Type::Model(frbc_actuator_description().clone())),
            required("List of all actuators."),
        )
        .field(
            "storage",
            Type::Model(frbc_storage_description().clone()),
            required("Details of the storage."),
        )
);
