//! The Power Profile Based Control (PPBC) classes of `core/emplan.py`.

use eos_coremodel::pydantic::pydantic_base_model;
use eos_pydantic::schema::{Field, Type};
use eos_pydantic::value::Value;

use super::enums::ppbc_power_sequence_status;
use super::instruction::instruction_model;
use super::values::power_forecast_value;
use super::{date_time, duration, literal, model_class, none, required};

model_class!(
    /// `core/emplan.py:PPBCPowerSequenceElement`: Defines a segment of a power sequence with specific duration and power values.
    ppbc_power_sequence_element,
    pydantic_base_model("PPBCPowerSequenceElement")
        .field(
            "duration",
            duration(),
            required("Duration of the sequence element."),
        )
        .field(
            "power_values",
            Type::list(Type::Model(power_forecast_value().clone())),
            required("Forecasted power values for the duration, one per CommodityQuantity."),
        )
);

model_class!(
    /// `core/emplan.py:PPBCPowerSequence`: Defines a specific power sequence pattern with timing and interruptibility properties.
    ppbc_power_sequence,
    pydantic_base_model("PPBCPowerSequence")
        .field(
            "id",
            Type::Str,
            required("Unique identifier of the PowerSequence within its container."),
        )
        .field(
            "elements",
            Type::list(Type::Model(ppbc_power_sequence_element().clone())),
            required("Ordered list of sequence elements representing power behavior."),
        )
        .field(
            "is_interruptible",
            Type::Bool,
            required("Indicates whether this sequence can be interrupted."),
        )
        .field(
            "max_pause_before",
            Type::optional(duration()),
            none("Maximum allowed pause before this sequence starts after the previous one."),
        )
        .field(
            "abnormal_condition_only",
            Type::Bool,
            required("True if sequence is only applicable in abnormal conditions."),
        )
);

model_class!(
    /// `core/emplan.py:PPBCPowerSequenceContainer`: Groups alternative power sequences for a specific phase of operation.
    ppbc_power_sequence_container,
    pydantic_base_model("PPBCPowerSequenceContainer")
        .field(
            "id",
            Type::Str,
            required("Unique identifier of the PowerSequenceContainer within its parent PowerProfileDefinition."),
        )
        .field(
            "power_sequences",
            Type::list(Type::Model(ppbc_power_sequence().clone())),
            required("List of alternative PowerSequences. One will be selected by the CEM."),
        )
);

model_class!(
    /// `core/emplan.py:PPBCPowerProfileDefinition`: Defines a complete power profile for Power Profile Based Control.
    ppbc_power_profile_definition,
    pydantic_base_model("PPBCPowerProfileDefinition")
        .field(
            "id",
            Type::Str,
            required("Unique identifier of the PowerProfileDefinition within the ResourceManager session."),
        )
        .field(
            "start_time",
            date_time(),
            required("Earliest possible start time of the first PowerSequence."),
        )
        .field(
            "end_time",
            date_time(),
            required("Latest time the last PowerSequence must be completed."),
        )
        .field(
            "power_sequences_containers",
            Type::list(Type::Model(ppbc_power_sequence_container().clone())),
            required("List of containers for alternative power sequences, in chronological order."),
        )
);

model_class!(
    /// `core/emplan.py:PPBCPowerSequenceContainerStatus`: Reports the status of a specific power sequence container execution.
    ppbc_power_sequence_container_status,
    pydantic_base_model("PPBCPowerSequenceContainerStatus")
        .field(
            "power_profile_id",
            Type::Str,
            required("ID of the related PowerProfileDefinition."),
        )
        .field(
            "sequence_container_id",
            Type::Str,
            required("ID of the PowerSequenceContainer being reported on."),
        )
        .field(
            "selected_sequence_id",
            Type::optional(Type::Str),
            none("ID of the selected PowerSequence, if any."),
        )
        .field(
            "progress",
            Type::optional(duration()),
            none("Elapsed time since the selected sequence started, if applicable."),
        )
        .field(
            "status",
            Type::Enum(ppbc_power_sequence_status().clone()),
            required("Status of the selected PowerSequence."),
        )
);

model_class!(
    /// `core/emplan.py:PPBCPowerProfileStatus`: Reports the current status of a power profile execution.
    ppbc_power_profile_status,
    pydantic_base_model("PPBCPowerProfileStatus")
        .field(
            "type",
            literal("PPBCPowerProfileStatus"),
            Field::default(Value::from("PPBCPowerProfileStatus")),
        )
        .field(
            "sequence_container_status",
            Type::list(Type::Model(ppbc_power_sequence_container_status().clone())),
            required("Status list for all sequence containers in the PowerProfileDefinition."),
        )
);

model_class!(
    /// `core/emplan.py:PPBCScheduleInstruction`: Represents an instruction to schedule execution of a specific power sequence.
    ppbc_schedule_instruction,
    instruction_model("PPBCScheduleInstruction")
        .field(
            "type",
            literal("PPBCScheduleInstruction"),
            Field::default(Value::from("PPBCScheduleInstruction")),
        )
        .field(
            "power_profile_id",
            Type::Str,
            required("ID of the PowerProfileDefinition being scheduled."),
        )
        .field(
            "sequence_container_id",
            Type::Str,
            required("ID of the container with the selected sequence."),
        )
        .field(
            "power_sequence_id",
            Type::Str,
            required("ID of the selected PowerSequence."),
        )
);

model_class!(
    /// `core/emplan.py:PPBCStartInterruptionInstruction`: Represents an instruction to interrupt execution of a running power sequence.
    ppbc_start_interruption_instruction,
    instruction_model("PPBCStartInterruptionInstruction")
        .field(
            "type",
            literal("PPBCStartInterruptionInstruction"),
            Field::default(Value::from("PPBCStartInterruptionInstruction")),
        )
        .field(
            "power_profile_id",
            Type::Str,
            required("ID of the PowerProfileDefinition whose sequence is being interrupted."),
        )
        .field(
            "sequence_container_id",
            Type::Str,
            required("ID of the container containing the sequence."),
        )
        .field(
            "power_sequence_id",
            Type::Str,
            required("ID of the PowerSequence to be interrupted."),
        )
);

model_class!(
    /// `core/emplan.py:PPBCEndInterruptionInstruction`: Represents an instruction to resume execution of a previously interrupted power sequence.
    ppbc_end_interruption_instruction,
    instruction_model("PPBCEndInterruptionInstruction")
        .field(
            "type",
            literal("PPBCEndInterruptionInstruction"),
            Field::default(Value::from("PPBCEndInterruptionInstruction")),
        )
        .field(
            "power_profile_id",
            Type::Str,
            required("ID of the PowerProfileDefinition related to the ended interruption."),
        )
        .field(
            "sequence_container_id",
            Type::Str,
            required("ID of the container containing the sequence."),
        )
        .field(
            "power_sequence_id",
            Type::Str,
            required("ID of the PowerSequence for which the interruption ends."),
        )
);
