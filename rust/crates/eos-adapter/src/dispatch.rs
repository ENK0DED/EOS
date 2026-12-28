//! `adapter/dispatch.py`: the values the adapters hand over at control dispatch, the active
//! row of the solution and the active instructions.

use eos_data::timestamp::{instant_us, now};
use eos_emplan::emplan::plan::get_active_instructions;
use eos_loadfeed::support::field;
use eos_optimization::solution::{Column, OptimizationSolution};
use eos_pydantic::value::{Dict, Value};
use eos_time::{pystr, tz::TzArg};

use crate::{Error, Result};

/// `instruction_payload` (`adapter/adapterabc.py`): the operation mode and the control
/// values of a DDBC or FRBC instruction, `None` for the other types.
pub fn instruction_payload(instruction: &Value) -> Option<(&str, Dict)> {
    let kind = field(instruction, "type").as_str_like()?;
    if !matches!(kind, "DDBCInstruction" | "FRBCInstruction") {
        return None;
    }
    let mut values = Dict::new();
    let factor = "operation_mode_factor";
    values.insert(factor.into(), field(instruction, factor).clone());
    if kind == "FRBCInstruction" {
        for key in ["peak_shaving_threshold_w", "pv_charge_limit_w"] {
            let value = field(instruction, key);
            if !matches!(value, Value::None) {
                values.insert(key.into(), value.clone());
            }
        }
    }
    Some((
        field(instruction, "operation_mode_id").as_str_like()?,
        values,
    ))
}

/// `instruction.resource_id`: the instruction identifier before its last `@`.
pub fn resource_id(instruction: &Value) -> Result<String> {
    let Value::Model(model) = instruction else {
        return Err(Error::type_error("Expected an instruction"));
    };
    Ok(eos_coremodel::pydantic::getattr(model, "resource_id")
        .map_err(Error::from_core)?
        .str())
}

/// `active_solution_values`: key to value of the current interval in the order of the
/// columns, `date_time` first as ISO 8601 text. A value that is missing or not finite is
/// `None`. Empty without a solution or for an outdated one.
pub fn active_solution_values(
    solution: Option<&OptimizationSolution>,
) -> Result<Vec<(String, Value)>> {
    let Some(solution) = solution else {
        return Ok(vec![]);
    };
    let at = instant_us(&now()?)?;
    if let Some(end) = &solution.valid_until
        && at >= instant_us(end)?
    {
        return Ok(vec![]);
    }
    let mut current = None;
    for (row, start) in solution.solution.index.iter().enumerate().rev() {
        if instant_us(start)? <= at {
            current = Some((row, start));
            break;
        }
    }
    let Some((row, start)) = current else {
        return Ok(vec![]);
    };
    let start = start.in_timezone(&TzArg::Name("UTC".to_owned()))?;
    let mut values = vec![("date_time".to_owned(), start.isoformat('T')?.into())];
    for (key, column) in &solution.solution.columns {
        let value = match column {
            Column::Floats(values) => values.get(row).copied(),
            Column::Optional(values) => values.get(row).copied().flatten(),
        };
        values.push((
            key.clone(),
            value
                .filter(|value| value.is_finite())
                .map_or(Value::None, Value::Float),
        ));
    }
    Ok(values)
}

/// `active_instruction_states`: resource (device) identifier to the lower-case operation
/// mode and the control values of each active instruction. Home Assistant states are lower
/// case by convention. Without a plan there are none.
pub fn active_instruction_states(plan: &Value) -> Result<Vec<(String, (String, Dict))>> {
    if matches!(plan, Value::None) {
        return Ok(vec![]);
    }
    let mut states: Vec<(String, (String, Dict))> = Vec::new();
    for instruction in &get_active_instructions(plan, None).map_err(Error::from_core)? {
        let Some((mode, values)) = instruction_payload(instruction) else {
            continue;
        };
        let state = (pystr::lower(mode), values);
        let resource = resource_id(instruction)?;
        match states.iter_mut().find(|(known, _)| *known == resource) {
            Some(known) => known.1 = state,
            None => states.push((resource, state)),
        }
    }
    Ok(states)
}
