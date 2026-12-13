//! The Power Envelope Based Control (PEBC) classes of `core/emplan.py`.

use eos_coremodel::error::{PyError, PyResult};
use eos_coremodel::pydantic::{getattr, pydantic_base_model};
use eos_pydantic::schema::{Field, Type};
use eos_pydantic::value::{ModelInstance, Value};
use eos_pydantic_time::objects;
use eos_time::duration::Duration;

use super::enums::{
    commodity_quantity, pebc_power_envelope_consequence_type, pebc_power_envelope_limit_type,
};
use super::instruction::{add_durations, instruction_model, zero_duration};
use super::values::number_range;
use super::{date_time, described, duration, literal, model_class, none, required};

model_class!(
    /// `core/emplan.py:PEBCAllowedLimitRange`: Defines the permissible range for power envelope limits in PEBC.
    pebc_allowed_limit_range,
    pydantic_base_model("PEBCAllowedLimitRange")
        .field(
            "commodity_quantity",
            Type::Enum(commodity_quantity().clone()),
            required("Type of power quantity this range applies to."),
        )
        .field(
            "limit_type",
            Type::Enum(pebc_power_envelope_limit_type().clone()),
            required("Whether this range applies to the upper or lower power envelope limit."),
        )
        .field(
            "range_boundary",
            Type::Model(number_range().clone()),
            required("Range of values the CEM can choose for the power envelope."),
        )
        .field(
            "abnormal_condition_only",
            Type::optional(Type::Bool),
            described(Field::default(Value::Bool(false)), "Indicates if this range can only be used during an abnormal condition."),
        )
);

model_class!(
    /// `core/emplan.py:PEBCPowerConstraints`: Defines the constraints for power envelope control during a specific time period.
    pebc_power_constraints,
    pydantic_base_model("PEBCPowerConstraints")
        .field(
            "id",
            Type::Str,
            required("Unique identifier of this PowerConstraints set."),
        )
        .field(
            "valid_from",
            date_time(),
            required("Timestamp when these constraints become valid."),
        )
        .field(
            "valid_until",
            Type::optional(date_time()),
            none("Optional end time of validity for these constraints."),
        )
        .field(
            "consequence_type",
            Type::Enum(pebc_power_envelope_consequence_type().clone()),
            required("The type of consequence when limiting power."),
        )
        .field(
            "allowed_limit_ranges",
            Type::list(Type::Model(pebc_allowed_limit_range().clone())),
            required("List of allowed power envelope limit ranges. Must contain at least one UPPER_LIMIT and one LOWER_LIMIT."),
        )
);

model_class!(
    /// `core/emplan.py:PEBCEnergyConstraints`: Defines energy constraints over a time period for Power Envelope Based Control.
    pebc_energy_constraints,
    pydantic_base_model("PEBCEnergyConstraints")
        .field(
            "id",
            Type::Str,
            required("Unique identifier of this EnergyConstraints object."),
        )
        .field(
            "valid_from",
            date_time(),
            required("Start time for which this constraint is valid."),
        )
        .field(
            "valid_until",
            date_time(),
            required("End time for which this constraint is valid."),
        )
        .field(
            "upper_average_power",
            Type::Float,
            required("Maximum average power over the given time period. Used to derive maximum energy content."),
        )
        .field(
            "lower_average_power",
            Type::Float,
            required("Minimum average power over the given time period. Used to derive minimum energy content."),
        )
        .field(
            "commodity_quantity",
            Type::Enum(commodity_quantity().clone()),
            required("The commodity or type of power to which this applies."),
        )
);

model_class!(
    /// `core/emplan.py:PEBCPowerEnvelopeElement`: Defines a segment of a power envelope for a specific duration.
    pebc_power_envelope_element,
    pydantic_base_model("PEBCPowerEnvelopeElement")
        .field(
            "duration",
            duration(),
            required("Duration of this power envelope element."),
        )
        .field(
            "upper_limit",
            Type::Float,
            required("Upper power limit for the given commodity_quantity. Shall match PEBC.AllowedLimitRange with limit_type UPPER_LIMIT."),
        )
        .field(
            "lower_limit",
            Type::Float,
            required("Lower power limit for the given commodity_quantity. Shall match PEBC.AllowedLimitRange with limit_type LOWER_LIMIT."),
        )
);

model_class!(
    /// `core/emplan.py:PEBCPowerEnvelope`: Defines a complete power envelope constraint for a specific commodity quantity.
    pebc_power_envelope,
    pydantic_base_model("PEBCPowerEnvelope")
        .field(
            "id",
            Type::Str,
            required("Unique identifier of this PEBC.PowerEnvelope, scoped to the ResourceManager."),
        )
        .field(
            "commodity_quantity",
            Type::Enum(commodity_quantity().clone()),
            required("Type of power quantity the envelope applies to."),
        )
        .field(
            "power_envelope_elements",
            Type::list(Type::Model(pebc_power_envelope_element().clone())),
            required("Chronologically ordered list of PowerEnvelopeElements. Defines how power should be constrained over time.").min_length(1),
        )
);

model_class!(
    /// `core/emplan.py:PEBCInstruction`: Represents a control instruction for Power Envelope Based Control.
    pebc_instruction,
    instruction_model("PEBCInstruction")
        .field(
            "type",
            literal("PEBCInstruction"),
            Field::default(Value::from("PEBCInstruction")),
        )
        .field(
            "power_constraints_id",
            Type::Str,
            required("ID of the associated PEBC.PowerConstraints."),
        )
        .field(
            "power_envelopes",
            Type::list(Type::Model(pebc_power_envelope().clone())),
            required("List of PowerEnvelopes to follow. One per CommodityQuantity, max one per type.").min_length(1),
        )
);

/// `PEBCInstruction.duration()`: for each power envelope the sum of the durations of its
/// elements from `Duration(seconds=0)`, and the longest of them (the first of equal ones),
/// `None` without power envelopes.
///
/// The errors are those of Python for an instance that `model_construct` filled with other
/// values: `AttributeError` for a missing attribute, `TypeError` for a value that is not
/// iterable or no duration (an instruction as an element gives its method `duration`).
pub(crate) fn instruction_duration(instance: &ModelInstance) -> PyResult<Option<Value>> {
    let mut longest: Option<Duration> = None;
    for envelope in super::python_iter(&getattr(instance, "power_envelopes")?)? {
        let mut total = zero_duration()?;
        for element in super::python_iter(&attribute(&envelope, "power_envelope_elements")?)? {
            // `element.duration` of an instruction is its bound method `duration` (a
            // non-data descriptor of the class), unless its `__dict__` holds the name.
            if let Value::Model(instance) = &element
                && super::instruction::is_instruction(instance)
                && !instance.dict.iter().any(|(name, _)| name == "duration")
            {
                return Err(PyError::type_error(
                    "unsupported operand type(s) for +=: 'Duration' and 'method'",
                ));
            }
            let element_duration = attribute(&element, "duration")?;
            let Some(element_duration) = objects::as_duration(&element_duration) else {
                return Err(PyError::type_error(format!(
                    "unsupported operand type(s) for +=: 'Duration' and '{}'",
                    super::py_type_name(&element_duration)
                )));
            };
            total = add_durations(&total, element_duration)?;
        }
        // `max()` keeps the first of equal items: it replaces only on `>`.
        if longest.as_ref().is_none_or(|current| total.td > current.td) {
            longest = Some(total);
        }
    }
    Ok(longest.map(objects::from_duration))
}

/// `value.<name>` of a model, else `AttributeError`.
fn attribute(value: &Value, name: &str) -> PyResult<Value> {
    match value {
        Value::Model(instance) => getattr(instance, name),
        other => Err(PyError::attribute(format!(
            "'{}' object has no attribute '{name}'",
            super::py_type_name(other)
        ))),
    }
}
