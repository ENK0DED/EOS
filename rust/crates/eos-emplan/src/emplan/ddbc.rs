//! The Demand Driven Based Control (DDBC) classes of `core/emplan.py`.

use eos_coremodel::pydantic::pydantic_base_model;
use eos_pydantic::schema::{Field, Type};
use eos_pydantic::value::Value;

use super::instruction::instruction_model;
use super::values::{number_range, power_range, timer, transition};
use super::{date_time, described, duration, literal, model_class, none, required};

model_class!(
    /// `core/emplan.py:DDBCOperationMode`: Operation Mode for Demand Driven Based Control (DDBC).
    ddbc_operation_mode,
    pydantic_base_model("DDBCOperationMode")
        .field(
            "id",
            Type::Str,
            required("ID of the operation mode. Must be unique within the actuator description."),
        )
        .field(
            "diagnostic_label",
            Type::optional(Type::Str),
            none("Human-readable name/description for diagnostics (not for HMI)."),
        )
        .field(
            "power_ranges",
            Type::list(Type::Model(power_range().clone())),
            required("Power ranges associated with this operation mode. At least one per CommodityQuantity."),
        )
        .field(
            "supply_range",
            Type::Model(number_range().clone()),
            required("Supply rate that can match the demand rate, mapped from factor 0 to 1."),
        )
        .field(
            "running_costs",
            Type::Model(number_range().clone()),
            required("Additional cost per second (excluding commodity cost). Represents uncertainty, not linked to factor."),
        )
        .field(
            "abnormal_condition_only",
            Type::optional(Type::Bool),
            described(Field::default(Value::Bool(false)), "Whether this operation mode may only be used during abnormal conditions."),
        )
);

model_class!(
    /// `core/emplan.py:DDBCActuatorStatus`: Current status of a DDBC Actuator.
    ddbc_actuator_status,
    pydantic_base_model("DDBCActuatorStatus")
        .field(
            "type",
            literal("DDBCActuatorStatus"),
            Field::default(Value::from("DDBCActuatorStatus")),
        )
        .field(
            "active_operation_mode_id",
            Type::Str,
            required("Currently active operation mode ID."),
        )
        .field(
            "operation_mode_factor",
            Type::Float,
            required("Factor with which the operation mode is configured (0 to 1).").ge(0_i64).le(1_i64),
        )
        .field(
            "previous_operation_mode_id",
            Type::optional(Type::Str),
            none("Previously active operation mode ID. Required unless this is the first mode."),
        )
        .field(
            "transition_timestamp",
            Type::optional(date_time()),
            none("Timestamp of transition to the active operation mode."),
        )
);

model_class!(
    /// `core/emplan.py:DDBCActuatorDefinition`: Definition of an Actuator for Demand Driven Based Control (DDBC).
    ddbc_actuator_definition,
    pydantic_base_model("DDBCActuatorDefinition")
        .field(
            "id",
            Type::Str,
            required("ID of this actuator. Must be unique in the ResourceManager scope during the session."),
        )
        .field(
            "diagnostic_label",
            Type::optional(Type::Str),
            none("Human-readable name/description for diagnostics (not for HMI)."),
        )
        .field(
            "supported_commodities",
            Type::list(Type::Str),
            required("Commodities supported by this actuator. Must include at least one."),
        )
        .field(
            "operation_modes",
            Type::list(Type::Model(ddbc_operation_mode().clone())),
            required("List of available operation modes for this actuator. Must include at least one."),
        )
        .field(
            "transitions",
            Type::list(Type::Model(transition().clone())),
            required("List of transitions between operation modes. Must include at least one."),
        )
        .field(
            "timers",
            Type::list(Type::Model(timer().clone())),
            required("List of timers associated with transitions. Can be empty."),
        )
);

model_class!(
    /// `core/emplan.py:DDBCActuatorDescription`: Description of an Actuator for Demand Driven Based Control (DDBC).
    ddbc_actuator_description,
    pydantic_base_model("DDBCActuatorDescription")
        .subclass_of(ddbc_actuator_definition())
        .field(
            "id",
            Type::Str,
            required("ID of this actuator. Must be unique in the ResourceManager scope during the session."),
        )
        .field(
            "diagnostic_label",
            Type::optional(Type::Str),
            none("Human-readable name/description for diagnostics (not for HMI)."),
        )
        .field(
            "supported_commodities",
            Type::list(Type::Str),
            required("Commodities supported by this actuator. Must include at least one."),
        )
        .field(
            "operation_modes",
            Type::list(Type::Model(ddbc_operation_mode().clone())),
            required("List of available operation modes for this actuator. Must include at least one."),
        )
        .field(
            "transitions",
            Type::list(Type::Model(transition().clone())),
            required("List of transitions between operation modes. Must include at least one."),
        )
        .field(
            "timers",
            Type::list(Type::Model(timer().clone())),
            required("List of timers associated with transitions. Can be empty."),
        )
        .field(
            "status",
            Type::Model(ddbc_actuator_status().clone()),
            required("Present status of this actuator."),
        )
);

model_class!(
    /// `core/emplan.py:DDBCSystemDescription`: Complete system description for Demand Driven Based Control (DDBC).
    ddbc_system_description,
    pydantic_base_model("DDBCSystemDescription")
        .field(
            "valid_from",
            date_time(),
            required("Moment this DDBC.SystemDescription starts to be valid. If immediately valid, it should be now or in the past."),
        )
        .field(
            "actuators",
            Type::list(Type::Model(ddbc_actuator_description().clone())),
            required("List of all available actuators in the system. Shall contain at least one DDBC.ActuatorAggregated."),
        )
        .field(
            "present_demand_rate",
            Type::Model(number_range().clone()),
            required("Present demand rate that needs to be satisfied by the system."),
        )
        .field(
            "provides_average_demand_rate_forecast",
            Type::Bool,
            required("Indicates whether a demand rate forecast is provided through DDBC.AverageDemandRateForecast."),
        )
);

model_class!(
    /// `core/emplan.py:DDBCInstruction`: Instruction for Demand Driven Based Control (DDBC).
    ddbc_instruction,
    instruction_model("DDBCInstruction")
        .field(
            "type",
            literal("DDBCInstruction"),
            Field::default(Value::from("DDBCInstruction")),
        )
        .field(
            "actuator_id",
            Type::Str,
            required("ID of the actuator this instruction belongs to."),
        )
        .field(
            "operation_mode_id",
            Type::Str,
            required("ID of the DDBC.OperationMode to apply."),
        )
        .field(
            "operation_mode_factor",
            Type::Float,
            required("Factor with which the operation mode should be applied (0 to 1).").ge(0_i64).le(1_i64),
        )
);

model_class!(
    /// `core/emplan.py:DDBCAverageDemandRateForecastElement`: Element of a demand rate forecast for DDBC.
    ddbc_average_demand_rate_forecast_element,
    pydantic_base_model("DDBCAverageDemandRateForecastElement")
        .field(
            "duration",
            duration(),
            required("Duration of this forecast element."),
        )
        .field(
            "demand_rate_upper_limit",
            Type::optional(Type::Float),
            none("100% upper limit of demand rate range."),
        )
        .field(
            "demand_rate_upper_95PPR",
            Type::optional(Type::Float),
            none("95% upper limit of demand rate range."),
        )
        .field(
            "demand_rate_upper_68PPR",
            Type::optional(Type::Float),
            none("68% upper limit of demand rate range."),
        )
        .field(
            "demand_rate_expected",
            Type::Float,
            required("Expected demand rate (fill level increase/decrease per second)."),
        )
        .field(
            "demand_rate_lower_68PPR",
            Type::optional(Type::Float),
            none("68% lower limit of demand rate range."),
        )
        .field(
            "demand_rate_lower_95PPR",
            Type::optional(Type::Float),
            none("95% lower limit of demand rate range."),
        )
        .field(
            "demand_rate_lower_limit",
            Type::optional(Type::Float),
            none("100% lower limit of demand rate range."),
        )
);

model_class!(
    /// `core/emplan.py:DDBCAverageDemandRateForecast`: Complete demand rate forecast for DDBC.
    ddbc_average_demand_rate_forecast,
    pydantic_base_model("DDBCAverageDemandRateForecast")
        .field(
            "start_time",
            date_time(),
            required("Start time of the average demand rate forecast profile."),
        )
        .field(
            "elements",
            Type::list(Type::Model(ddbc_average_demand_rate_forecast_element().clone())),
            required("List of forecast elements in chronological order."),
        )
);
