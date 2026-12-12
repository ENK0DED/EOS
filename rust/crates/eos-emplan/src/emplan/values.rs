//! The S2 basic values of `core/emplan.py` (`PowerValue` to `InstructionStatusUpdate`),
//! `ResourceManagerDetails` and the power forecast (`PowerForecastElement`, `PowerForecast`):
//! every class before `BaseInstruction`.

use eos_coremodel::pydantic::pydantic_base_model;
use eos_pydantic::schema::{Config, Extra, Field, Type};
use eos_pydantic::value::Value;

use super::enums::{
    commodity, commodity_quantity, control_type, currency, instruction_status,
    reception_status_values, role_type,
};
use super::{date_time, described, duration, literal, model_class};

/// `Field(..., json_schema_extra={"description": text})`.
fn required(text: &str) -> Field {
    described(Field::required(), text)
}

/// `Field(None, json_schema_extra={"description": text})`.
fn none(text: &str) -> Field {
    described(Field::default(Value::None), text)
}

const QUANTITY: &str = "The power quantity the value refers to.";

model_class!(
    /// `core/emplan.py:PowerValue`: a power value with its commodity quantity.
    power_value,
    pydantic_base_model("PowerValue")
        .field(
            "commodity_quantity",
            Type::Enum(commodity_quantity().clone()),
            required(QUANTITY),
        )
        .field(
            "value",
            Type::Float,
            required("Power value expressed in the unit associated with the CommodityQuantity."),
        )
);

model_class!(
    /// `core/emplan.py:PowerForecastValue`: a forecast power value with its confidence
    /// intervals.
    power_forecast_value,
    pydantic_base_model("PowerForecastValue")
        .field(
            "value_upper_limit",
            Type::optional(Type::Float),
            none("The upper boundary of the range with 100% certainty the power value is in it."),
        )
        .field(
            "value_upper_95PPR",
            Type::optional(Type::Float),
            none("The upper boundary of the range with 95% certainty the power value is in it."),
        )
        .field(
            "value_upper_68PPR",
            Type::optional(Type::Float),
            none("The upper boundary of the range with 68% certainty the power value is in it."),
        )
        .field(
            "value_expected",
            Type::Float,
            required("The expected power value."),
        )
        .field(
            "value_lower_68PPR",
            Type::optional(Type::Float),
            none("The lower boundary of the range with 68% certainty the power value is in it."),
        )
        .field(
            "value_lower_95PPR",
            Type::optional(Type::Float),
            none("The lower boundary of the range with 95% certainty the power value is in it."),
        )
        .field(
            "value_lower_limit",
            Type::optional(Type::Float),
            none("The lower boundary of the range with 100% certainty the power value is in it."),
        )
        .field(
            "commodity_quantity",
            Type::Enum(commodity_quantity().clone()),
            required(QUANTITY),
        )
);

model_class!(
    /// `core/emplan.py:PowerRange`: a range of power values of one commodity quantity.
    power_range,
    pydantic_base_model("PowerRange")
        .field(
            "start_of_range",
            Type::Float,
            required("Power value that defines the start of the range."),
        )
        .field(
            "end_of_range",
            Type::Float,
            required("Power value that defines the end of the range."),
        )
        .field(
            "commodity_quantity",
            Type::Enum(commodity_quantity().clone()),
            required("The power quantity the values refer to."),
        )
);

model_class!(
    /// `core/emplan.py:NumberRange`: a range of numbers.
    number_range,
    pydantic_base_model("NumberRange")
        .field(
            "start_of_range",
            Type::Float,
            required("Number that defines the start of the range."),
        )
        .field(
            "end_of_range",
            Type::Float,
            required("Number that defines the end of the range."),
        )
);

model_class!(
    /// `core/emplan.py:PowerMeasurement`: power values measured at one time.
    power_measurement,
    pydantic_base_model("PowerMeasurement")
        .field(
            "type",
            literal("PowerMeasurement"),
            Field::default("PowerMeasurement"),
        )
        .field(
            "measurement_timestamp",
            date_time(),
            required("Timestamp when PowerValues were measured."),
        )
        .field(
            "values",
            Type::list(Type::Model(power_value().clone())),
            required(
                "Array of measured PowerValues. Shall contain at least one item and at most one item per 'commodity_quantity' (defined inside the PowerValue).",
            ),
        )
);

model_class!(
    /// `core/emplan.py:EnergyMeasurement`: energy meter readouts at one time.
    energy_measurement,
    pydantic_base_model("EnergyMeasurement")
        .field(
            "type",
            literal("EnergyMeasurement"),
            Field::default("EnergyMeasurement"),
        )
        .field(
            "measurement_timestamp",
            date_time(),
            required("Timestamp when energy values were measured."),
        )
        .field(
            "last_reset",
            Type::optional(date_time()),
            none("Timestamp when the energy meter's cumulative counter was last reset."),
        )
        .field(
            "values",
            Type::list(Type::Model(power_value().clone())),
            required(
                "Array of measured energy values. Shall contain at least one item and at most one item per 'commodity_quantity' (defined inside the PowerValue).",
            ),
        )
);

model_class!(
    /// `core/emplan.py:Role`: a role type for a commodity.
    role,
    pydantic_base_model("Role")
        .field(
            "role",
            Type::Enum(role_type().clone()),
            required("Role type for the given commodity."),
        )
        .field(
            "commodity",
            Type::Enum(commodity().clone()),
            required("Commodity the role refers to."),
        )
);

model_class!(
    /// `core/emplan.py:ReceptionStatus`: the outcome of a data reception.
    reception_status,
    pydantic_base_model("ReceptionStatus")
        .field(
            "status",
            Type::Enum(reception_status_values().clone()),
            required("Enumeration of status values indicating reception outcome."),
        )
        .field(
            "diagnostic_label",
            Type::optional(Type::Str),
            none(
                "Optional diagnostic label providing additional information for debugging. Not intended for Human-Machine Interface (HMI) use.",
            ),
        )
);

model_class!(
    /// `core/emplan.py:Transition`: a permitted transition between operation modes; `from_`
    /// has the alias `from`, the config adds `populate_by_name` and `extra="forbid"`.
    transition,
    pydantic_base_model("Transition")
        .config(Config {
            populate_by_name: true,
            extra: Extra::Forbid,
            ..eos_coremodel::pydantic::pydantic_base_config()
        })
        .field(
            "id",
            Type::Str,
            required(
                "ID of the Transition. Shall be unique in the scope of the OMBC.SystemDescription, FRBC.ActuatorDescription, or DDBC.ActuatorDescription in which it is used.",
            ),
        )
        .field(
            "from_",
            Type::Str,
            required(
                "ID of the OperationMode that should be switched from. Exact type depends on the ControlType.",
            )
            .alias("from"),
        )
        .field(
            "to",
            Type::Str,
            required(
                "ID of the OperationMode that will be switched to. Exact type depends on the ControlType.",
            ),
        )
        .field(
            "start_timers",
            Type::list(Type::Str),
            required(
                "List of IDs of Timers that will be (re)started when this Transition is initiated.",
            ),
        )
        .field(
            "blocking_timers",
            Type::list(Type::Str),
            required(
                "List of IDs of Timers that block this Transition from initiating while at least one of them is not yet finished.",
            ),
        )
        .field(
            "transition_costs",
            Type::optional(Type::Float),
            none(
                "Absolute costs for going through this Transition, in the currency defined in ResourceManagerDetails.",
            ),
        )
        .field(
            "transition_duration",
            Type::optional(duration()),
            none(
                "Time between initiation of this Transition and when the device behaves according to the target Operation Mode. Assumed negligible if not provided.",
            ),
        )
        .field(
            "abnormal_condition_only",
            Type::Bool,
            required(
                "Indicates whether this Transition may only be used during an abnormal condition.",
            ),
        )
);

model_class!(
    /// `core/emplan.py:Timer`: a timing constraint for transitions.
    timer,
    pydantic_base_model("Timer")
        .field(
            "id",
            Type::Str,
            required(
                "ID of the Timer. Shall be unique in the scope of the OMBC.SystemDescription, FRBC.ActuatorDescription, or DDBC.ActuatorDescription in which it is used.",
            ),
        )
        .field(
            "diagnostic_label",
            Type::optional(Type::Str),
            none(
                "Human readable name/description of the Timer. This element is only intended for diagnostic purposes and not for HMI applications.",
            ),
        )
        .field(
            "duration",
            duration(),
            required("The time it takes for the Timer to finish after it has been started."),
        )
        .field(
            "finished_at",
            date_time(),
            required(
                "Timestamp indicating when the Timer will be finished. If in the future, the timer is not yet finished. If in the past, the timer is finished. If the timer was never started, this can be an arbitrary timestamp in the past.",
            ),
        )
);

model_class!(
    /// `core/emplan.py:InstructionStatusUpdate`: the status of an instruction.
    instruction_status_update,
    pydantic_base_model("InstructionStatusUpdate")
        .field(
            "instruction_id",
            Type::Str,
            required("ID of this instruction, as provided by the CEM."),
        )
        .field(
            "status_type",
            Type::Enum(instruction_status().clone()),
            required("Present status of this instruction."),
        )
        .field(
            "timestamp",
            date_time(),
            required("Timestamp when the status_type last changed."),
        )
);

model_class!(
    /// `core/emplan.py:ResourceManagerDetails`: identity and capabilities of a resource
    /// manager.
    resource_manager_details,
    pydantic_base_model("ResourceManagerDetails")
        .field(
            "resource_id",
            Type::Str,
            required(
                "Identifier of the ResourceManager. Shall be unique within the scope of the CEM.",
            ),
        )
        .field(
            "name",
            Type::optional(Type::Str),
            none("Human readable name given by user."),
        )
        .field(
            "roles",
            Type::list(Type::Model(role().clone())),
            required("Each ResourceManager provides one or more energy Roles."),
        )
        .field(
            "manufacturer",
            Type::optional(Type::Str),
            none("Name of Manufacturer."),
        )
        .field(
            "model",
            Type::optional(Type::Str),
            none("Name of the model of the device."),
        )
        .field(
            "serial_number",
            Type::optional(Type::Str),
            none("Serial number of the device."),
        )
        .field(
            "firmware_version",
            Type::optional(Type::Str),
            none("Version identifier of the firmware used in the device."),
        )
        .field(
            "instruction_processing_delay",
            duration(),
            required(
                "The average time the system and device needs to process and execute an instruction.",
            ),
        )
        .field(
            "available_control_types",
            Type::list(Type::Enum(control_type().clone())),
            required("The control types supported by this ResourceManager."),
        )
        .field(
            "currency",
            Type::optional(Type::Enum(currency().clone())),
            none(
                "Currency to be used for all information regarding costs. Mandatory if cost information is published.",
            ),
        )
        .field(
            "provides_forecast",
            Type::Bool,
            required("Indicates whether the ResourceManager is able to provide PowerForecasts."),
        )
        .field(
            "provides_power_measurement_types",
            Type::list(Type::Enum(commodity_quantity().clone())),
            required(
                "Array of all CommodityQuantities that this ResourceManager can provide measurements for.",
            ),
        )
);

model_class!(
    /// `core/emplan.py:PowerForecastElement`: the forecast of one period.
    power_forecast_element,
    pydantic_base_model("PowerForecastElement")
        .field(
            "duration",
            duration(),
            required(
                "Duration of the PowerForecastElement. Defines the time window the power values apply to.",
            ),
        )
        .field(
            "power_values",
            Type::list(Type::Model(power_forecast_value().clone())),
            required(
                "The values of power that are expected for the given period. There shall be at least one PowerForecastValue, and at most one per CommodityQuantity.",
            )
            .min_length(1),
        )
);

model_class!(
    /// `core/emplan.py:PowerForecast`: a forecast profile of forecast elements.
    power_forecast,
    pydantic_base_model("PowerForecast")
        .field(
            "start_time",
            date_time(),
            required("Start time of time period that is covered by the profile."),
        )
        .field(
            "elements",
            Type::list(Type::Model(power_forecast_element().clone())),
            required(
                "Elements of which this forecast consists. Contains at least one element. Elements shall be placed in chronological order.",
            )
            .min_length(1),
        )
);
