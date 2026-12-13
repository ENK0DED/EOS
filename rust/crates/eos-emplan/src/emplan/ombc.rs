//! The Operation Mode Based Control (OMBC) classes of `core/emplan.py`.

use eos_coremodel::pydantic::pydantic_base_model;
use eos_pydantic::schema::{Field, Type};
use eos_pydantic::value::Value;

use super::instruction::instruction_model;
use super::values::{number_range, power_range, timer, transition};
use super::{date_time, literal, model_class, none, required};

model_class!(
    /// `core/emplan.py:OMBCOperationMode`: Operation Mode for Operation Mode Based Control (OMBC).
    ombc_operation_mode,
    pydantic_base_model("OMBCOperationMode")
        .field(
            "id",
            Type::Str,
            required("Unique ID of the OperationMode within the ResourceManager session."),
        )
        .field(
            "diagnostic_label",
            Type::optional(Type::Str),
            none("Human-readable label for diagnostics (not for HMI)."),
        )
        .field(
            "power_ranges",
            Type::list(Type::Model(power_range().clone())),
            required("List of power consumption or production ranges mapped to operation_mode_factor 0 to 1."),
        )
        .field(
            "running_costs",
            Type::optional(Type::Model(number_range().clone())),
            none("Estimated additional costs per second, excluding commodity cost. Represents uncertainty."),
        )
        .field(
            "abnormal_condition_only",
            Type::Bool,
            required("True if this mode can only be used during an abnormal condition."),
        )
);

model_class!(
    /// `core/emplan.py:OMBCStatus`: Reports the current operational status of an Operation Mode Based Control system.
    ombc_status,
    pydantic_base_model("OMBCStatus")
        .field(
            "type",
            literal("OMBCStatus"),
            Field::default(Value::from("OMBCStatus")),
        )
        .field(
            "active_operation_mode_id",
            Type::Str,
            required("ID of the currently active operation mode."),
        )
        .field(
            "operation_mode_factor",
            Type::Float,
            required("Factor with which the operation mode is configured (between 0 and 1).").ge(0.0_f64).le(1.0_f64),
        )
        .field(
            "previous_operation_mode_id",
            Type::optional(Type::Str),
            none("ID of the previously active operation mode, if known."),
        )
        .field(
            "transition_timestamp",
            Type::optional(date_time()),
            none("Timestamp of transition to the active operation mode, if applicable."),
        )
);

model_class!(
    /// `core/emplan.py:OMBCTimerStatus`: Current status of an OMBC Timer.
    ombc_timer_status,
    pydantic_base_model("OMBCTimerStatus")
        .field(
            "type",
            literal("OMBCTimerStatus"),
            Field::default(Value::from("OMBCTimerStatus")),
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
    /// `core/emplan.py:OMBCSystemDefinition`: Provides a comprehensive definition of an Operation Mode Based Control system.
    ombc_system_definition,
    pydantic_base_model("OMBCSystemDefinition")
        .field(
            "valid_from",
            date_time(),
            required("Start time from which this system description is valid. Must be in the past or present if immediately applicable."),
        )
        .field(
            "operation_modes",
            Type::list(Type::Model(ombc_operation_mode().clone())),
            required("List of operation modes available for the CEM to coordinate device behavior."),
        )
        .field(
            "transitions",
            Type::list(Type::Model(transition().clone())),
            required("Possible transitions between operation modes."),
        )
        .field(
            "timers",
            Type::list(Type::Model(timer().clone())),
            required("Timers specifying constraints for when transitions can occur."),
        )
);

model_class!(
    /// `core/emplan.py:OMBCSystemDescription`: Provides a comprehensive description of an Operation Mode Based Control system.
    ombc_system_description,
    pydantic_base_model("OMBCSystemDescription")
        .subclass_of(ombc_system_definition())
        .field(
            "valid_from",
            date_time(),
            required("Start time from which this system description is valid. Must be in the past or present if immediately applicable."),
        )
        .field(
            "operation_modes",
            Type::list(Type::Model(ombc_operation_mode().clone())),
            required("List of operation modes available for the CEM to coordinate device behavior."),
        )
        .field(
            "transitions",
            Type::list(Type::Model(transition().clone())),
            required("Possible transitions between operation modes."),
        )
        .field(
            "timers",
            Type::list(Type::Model(timer().clone())),
            required("Timers specifying constraints for when transitions can occur."),
        )
        .field(
            "status",
            Type::Model(ombc_status().clone()),
            required("Current status information, including the active operation mode and transition details."),
        )
);

model_class!(
    /// `core/emplan.py:OMBCInstruction`: Instruction for Operation Mode Based Control (OMBC).
    ombc_instruction,
    instruction_model("OMBCInstruction")
        .field(
            "type",
            literal("OMBCInstruction"),
            Field::default(Value::from("OMBCInstruction")),
        )
        .field(
            "operation_mode_id",
            Type::Str,
            required("ID of the OMBC.OperationMode to activate."),
        )
        .field(
            "operation_mode_factor",
            Type::Float,
            required("Factor with which the operation mode is configured (0 to 1).").ge(0.0_f64).le(1.0_f64),
        )
);
