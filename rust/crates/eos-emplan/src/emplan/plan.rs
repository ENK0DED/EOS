//! The unions `ResourceStatus` and `EnergyManagementInstruction` and the class
//! `EnergyManagementPlan` of `core/emplan.py`, with the methods of the plan.
//!
//! The methods take the plan as a `Value::Model` and change it in place where Python does
//! (`add_instruction`, `clear`). The instructions they return are copies of those of the
//! plan; in Python they are the same objects.

use std::cmp::Ordering;
use std::sync::{Arc, OnceLock};

use eos_coremodel::error::{PyError, PyResult};
use eos_coremodel::hint::{ClassRef, Hint};
use eos_coremodel::pydantic::{getattr, pydantic_base_model};
use eos_pydantic::model;
use eos_pydantic::schema::{ExtType, Field, ModelClass, Type};
use eos_pydantic::validate::CoreSchema;
use eos_pydantic::value::{Dict, Value, py_eq};
use eos_pydantic_time::objects;
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{self, Formatted, Input};

use super::instruction::{self, duration};
use super::values::{energy_measurement, power_measurement};
use super::{date_time, ddbc, frbc, none, ombc, pebc, ppbc, register, required};

/// `Annotated[Union[...], Field(discriminator="type")]` as a type: the tagged union of the
/// classes, by their `Literal` field `type`.
//
// WAITING: eos-pydantic: a discriminator inside `Annotated` in a container
// (`list[Annotated[Union[...], Field(discriminator=...)]]`). `Field::discriminator` applies
// to a field only; this type gives the schema `eos-pydantic` itself builds for such a field.
struct Discriminated {
    name: &'static str,
    schema: CoreSchema,
}

impl ExtType for Discriminated {
    fn name(&self) -> &str {
        self.name
    }

    fn core_schema(&self) -> CoreSchema {
        self.schema.clone()
    }
}

/// The tagged union of `classes` named `name`, from the schema of a field
/// `Union[...] = Field(discriminator="type")` of a class that is not kept.
fn discriminated(name: &'static str, classes: &[&Arc<ModelClass>]) -> Type {
    let union = Type::Union(classes.iter().map(|c| Type::Model(Arc::clone(c))).collect());
    let holder = pydantic_base_model(name)
        .field("value", union, Field::required().discriminator("type"))
        .build();
    let schema = holder.fields[0].schema.clone();
    Type::Ext(Arc::new(Discriminated { name, schema }))
}

/// The hint `Annotated[Union[...], Field(discriminator="type")]` as `repr` shows it below
/// the top level.
fn discriminated_hint(classes: &[&Arc<ModelClass>]) -> Hint {
    Hint::Annotated(
        Box::new(Hint::Union(
            classes
                .iter()
                .map(|c| Hint::Class(ClassRef::Model(Arc::clone(c))))
                .collect(),
        )),
        "FieldInfo(annotation=NoneType, required=True, discriminator='type')".to_owned(),
    )
}

fn resource_status_classes() -> [&'static Arc<ModelClass>; 9] {
    [
        power_measurement(),
        energy_measurement(),
        ppbc::ppbc_power_profile_status(),
        ombc::ombc_status(),
        frbc::frbc_actuator_status(),
        frbc::frbc_energy_status(),
        frbc::frbc_storage_status(),
        frbc::frbc_timer_status(),
        ddbc::ddbc_actuator_status(),
    ]
}

fn instruction_classes() -> [&'static Arc<ModelClass>; 7] {
    [
        pebc::pebc_instruction(),
        ppbc::ppbc_schedule_instruction(),
        ppbc::ppbc_start_interruption_instruction(),
        ppbc::ppbc_end_interruption_instruction(),
        ombc::ombc_instruction(),
        frbc::frbc_instruction(),
        ddbc::ddbc_instruction(),
    ]
}

/// `ResourceStatus`: the status models of the control types, by their field `type`.
#[must_use]
pub fn resource_status() -> Type {
    static TYPE: OnceLock<Type> = OnceLock::new();
    TYPE.get_or_init(|| discriminated("ResourceStatus", &resource_status_classes()))
        .clone()
}

/// The hint of `ResourceStatus` below the top level, for a class that holds it.
#[must_use]
pub fn resource_status_hint() -> Hint {
    discriminated_hint(&resource_status_classes())
}

/// `EnergyManagementInstruction`: the seven instruction classes, by their field `type`.
#[must_use]
pub fn energy_management_instruction() -> Type {
    static TYPE: OnceLock<Type> = OnceLock::new();
    TYPE.get_or_init(|| discriminated("EnergyManagementInstruction", &instruction_classes()))
        .clone()
}

/// `core/emplan.py:EnergyManagementPlan`: a coordinated energy management plan composed of
/// device control instructions.
#[must_use]
pub fn energy_management_plan() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let builder = pydantic_base_model("EnergyManagementPlan")
            .field("id", Type::Str, required("Unique ID for the energy management plan."))
            .field(
                "generated_at",
                date_time(),
                required("Timestamp when the plan was generated."),
            )
            .field(
                "valid_from",
                Type::optional(date_time()),
                none("Earliest start time of any instruction."),
            )
            .field(
                "valid_until",
                Type::optional(date_time()),
                none(
                    "Exclusive end of the plan. Open-ended instructions also expire at this time. None means the plan has no end time.",
                ),
            )
            .field(
                "instructions",
                Type::list(energy_management_instruction()),
                required("List of control instructions for the plan."),
            )
            .field(
                "comment",
                Type::optional(Type::Str),
                none("Optional comment or annotation for the plan."),
            );
        let instructions = Hint::Generic {
            origin: eos_coremodel::hint::Builtin::List,
            args: vec![discriminated_hint(&instruction_classes())],
            typing: false,
        };
        register(builder, vec![("instructions".to_owned(), instructions)])
    })
}

// --------------------------------------------------------------------------------------
// Methods
// --------------------------------------------------------------------------------------

/// `getattr(value, name)`: a field or computed field of a model (the `resource_id` of an
/// instruction as [`instruction::resource_id_of`] computes it), else `AttributeError`.
fn attribute(value: &Value, name: &str) -> PyResult<Value> {
    match value {
        Value::Model(instance)
            if name == "resource_id" && instruction::is_instruction(instance) =>
        {
            instruction::resource_id_of(instance)
        }
        Value::Model(instance) => getattr(instance, name),
        other => Err(PyError::attribute(format!(
            "'{}' object has no attribute '{name}'",
            super::py_type_name(other)
        ))),
    }
}

/// `value.timestamp()` of a date-time.
fn timestamp_of(value: &Value) -> PyResult<f64> {
    match objects::as_datetime(value) {
        Some(dt) => Ok(dt.timestamp()?),
        None => Err(PyError::attribute(format!(
            "'{}' object has no attribute 'timestamp'",
            super::py_type_name(value)
        ))),
    }
}

/// `instruction.execution_time.timestamp()`.
fn execution_timestamp(instruction: &Value) -> PyResult<f64> {
    timestamp_of(&attribute(instruction, "execution_time")?)
}

/// `instruction.execution_time + duration` of pendulum.
fn end_time(instruction: &Value, duration: &Value) -> PyResult<Value> {
    let start = attribute(instruction, "execution_time")?;
    match (objects::as_datetime(&start), objects::as_duration(duration)) {
        (Some(start), Some(duration)) => Ok(objects::from_datetime(start.plus_duration(duration)?)),
        _ => Err(PyError::type_error(format!(
            "unsupported operand type(s) for +: '{}' and '{}'",
            super::py_type_name(&start),
            super::py_type_name(duration)
        ))),
    }
}

/// `to_datetime()`: now in the local zone, from the clock of the `eos-time` context.
fn now_datetime() -> PyResult<DateTime> {
    match datetimeutil::to_datetime(&Input::None, &Input::None, &Input::None, false, false)? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(text) => Err(PyError::type_error(format!(
            "to_datetime() gave the text {text:?}"
        ))),
    }
}

/// `for item in plan.instructions`: the items as Python iterates them; `instructions` holds
/// any value after `model_construct`.
fn instructions(plan: &Value) -> PyResult<Vec<Value>> {
    super::python_iter(&attribute(plan, "instructions")?)
}

/// `plan.instructions.<method>`: the list of a plan, else the `AttributeError` of a value
/// without the list method `method` (`append`, `sort`).
fn instruction_list(plan: &Value, method: &str) -> PyResult<Vec<Value>> {
    match attribute(plan, "instructions")? {
        Value::List(items) => Ok(items),
        other => Err(PyError::attribute(format!(
            "'{}' object has no attribute '{method}'",
            super::py_type_name(&other)
        ))),
    }
}

/// `plan.instructions = value` without validation: Python changes the object in place.
fn set_instructions(plan: &mut Value, value: Value) -> PyResult<()> {
    let Value::Model(instance) = plan else {
        return Err(PyError::attribute(format!(
            "'{}' object has no attribute 'instructions'",
            super::py_type_name(plan)
        )));
    };
    match instance
        .dict
        .iter_mut()
        .find(|(name, _)| name == "instructions")
    {
        Some((_, field)) => *field = value,
        None => instance.dict.push(("instructions".to_owned(), value)),
    }
    Ok(())
}

/// `self.<name> = value` with `validate_assignment`.
fn assign(plan: &mut Value, name: &str, value: Value) -> PyResult<()> {
    Ok(model::setattr(plan, name, value)?)
}

/// The index of the first item with the least key (`min(..., key=...)`), or the greatest
/// with `greatest` (`max`): both keep the first of equal keys.
fn first_extreme(keys: &[f64], greatest: bool) -> Option<usize> {
    let mut best: Option<usize> = None;
    for (index, key) in keys.iter().enumerate() {
        let better = match best {
            None => true,
            Some(current) if greatest => *key > keys[current],
            Some(current) => *key < keys[current],
        };
        if better {
            best = Some(index);
        }
    }
    best
}

/// `EnergyManagementPlan._update_time_range`: `valid_from` is the earliest execution time,
/// `valid_until` the latest end, `None` if an instruction is open-ended; an empty plan is
/// valid from now, without end.
///
/// # Errors
///
/// `AttributeError` for an item that is no instruction, `ValueError` for a true value
/// that iterates nothing, the `ValidationError` of an assignment, and the errors of
/// `duration()` and of the date arithmetic.
pub fn update_time_range(plan: &mut Value) -> PyResult<()> {
    if !instruction::truthy(&attribute(plan, "instructions")?) {
        assign(plan, "valid_from", objects::from_datetime(now_datetime()?))?;
        return assign(plan, "valid_until", Value::None);
    }
    let items = instructions(plan)?;
    // `min()` reads the execution time and its key item by item.
    let mut starts = Vec::with_capacity(items.len());
    let mut keys = Vec::with_capacity(items.len());
    for item in &items {
        let start = attribute(item, "execution_time")?;
        keys.push(timestamp_of(&start)?);
        starts.push(start);
    }
    let Some(index) = first_extreme(&keys, false) else {
        // A true value that iterates nothing (a model instance without fields).
        return Err(PyError::value("min() iterable argument is empty"));
    };
    assign(plan, "valid_from", starts[index].clone())?;
    let mut end_times = Vec::with_capacity(items.len());
    for item in &items {
        let Some(item_duration) = duration(item)? else {
            return assign(plan, "valid_until", Value::None);
        };
        end_times.push(end_time(item, &item_duration)?);
    }
    let keys = end_times
        .iter()
        .map(timestamp_of)
        .collect::<PyResult<Vec<_>>>()?;
    let until = first_extreme(&keys, true).map_or(Value::None, |index| end_times[index].clone());
    assign(plan, "valid_until", until)
}

/// `plan.add_instruction(instruction)`: appends the instruction, sorts the instructions by
/// the timestamp of their execution time (stable) and updates the time range.
///
/// The instruction is not validated, as in Python: a value that is no instruction stays
/// in the list when the sort raises for it.
///
/// # Errors
///
/// `AttributeError` for an item without `execution_time` (the list keeps its order then),
/// the `ValidationError` of an assignment, and the errors of `duration()`.
pub fn add_instruction(plan: &mut Value, instruction: Value) -> PyResult<()> {
    let mut items = instruction_list(plan, "append")?;
    items.push(instruction);
    // `list.sort(key=...)` computes every key first; a key that raises leaves the list as
    // it was.
    let keys = items
        .iter()
        .map(execution_timestamp)
        .collect::<PyResult<Vec<_>>>();
    let keys = match keys {
        Ok(keys) => keys,
        Err(error) => {
            set_instructions(plan, Value::List(items))?;
            return Err(error);
        }
    };
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by(|a, b| keys[*a].partial_cmp(&keys[*b]).unwrap_or(Ordering::Equal));
    let mut slots: Vec<Option<Value>> = items.into_iter().map(Some).collect();
    let sorted = order
        .into_iter()
        .filter_map(|index| slots[index].take())
        .collect();
    set_instructions(plan, Value::List(sorted))?;
    update_time_range(plan)
}

/// `plan.clear()`: removes the instructions; the plan is valid from now without end.
/// `instructions.clear()` empties a list, a dict or a set (after `model_construct`), in
/// its place, and is the `clear()` of a plan held there, which changes that plan first.
///
/// # Errors
///
/// `AttributeError` for `instructions` without a method `clear` (before anything changes),
/// the `ValidationError` of an assignment; the `RecursionError` of `getattr` for plans
/// nested deeper than its limit.
pub fn clear(plan: &mut Value) -> PyResult<()> {
    let emptied = match attribute(plan, "instructions")? {
        Value::List(_) => Value::List(Vec::new()),
        Value::Dict(_) => Value::Dict(Dict::new()),
        Value::Set(_) => Value::Set(Vec::new()),
        // `getattr` copies the value only within its depth limit, which bounds this
        // recursion.
        Value::Model(inner) if Arc::ptr_eq(&inner.class, energy_management_plan()) => {
            let mut inner = Value::Model(inner);
            clear(&mut inner)?;
            inner
        }
        other => {
            return Err(PyError::attribute(format!(
                "'{}' object has no attribute 'clear'",
                super::py_type_name(&other)
            )));
        }
    };
    set_instructions(plan, emptied)?;
    assign(plan, "valid_from", objects::from_datetime(now_datetime()?))?;
    assign(plan, "valid_until", Value::None)
}

/// `plan.get_resources()`: the `resource_id` of each instruction, each once, in the order of
/// the instructions.
///
/// # Errors
///
/// `AttributeError` for an item that is no instruction.
pub fn get_resources(plan: &Value) -> PyResult<Vec<Value>> {
    let mut resource_ids: Vec<Value> = Vec::new();
    for item in instructions(plan)? {
        let resource_id = attribute(&item, "resource_id")?;
        if !resource_ids.iter().any(|known| py_eq(known, &resource_id)) {
            resource_ids.push(resource_id);
        }
    }
    Ok(resource_ids)
}

/// `now or to_datetime()`: the given date-time, or the clock read once. Its timestamp is
/// taken at each comparison, as Python does: a date-time whose `timestamp()` fails fails only
/// where Python compares it (not for a plan without instructions and `valid_until`).
fn resolve_now(now: Option<&DateTime>) -> PyResult<DateTime> {
    match now {
        Some(now) => Ok(now.clone()),
        None => now_datetime(),
    }
}

/// `plan.get_active_instructions(now)`: for each resource (in the order it first has an
/// instruction that started) the latest instruction that started at `now` or before (the
/// first of equal ones), if it is still active: open-ended, or `now` before its end. None
/// after the end of the plan. `now` is `to_datetime()` where it is `None`.
///
/// # Errors
///
/// `AttributeError` for an item that is no instruction, and the errors of `duration()` and
/// of the date arithmetic.
pub fn get_active_instructions(plan: &Value, now: Option<&DateTime>) -> PyResult<Vec<Value>> {
    let now = resolve_now(now)?;
    let valid_until = attribute(plan, "valid_until")?;
    if !matches!(valid_until, Value::None) && now.timestamp()? >= timestamp_of(&valid_until)? {
        return Ok(Vec::new());
    }
    let mut by_resource: Vec<(Value, Vec<Value>)> = Vec::new();
    for item in instructions(plan)? {
        if execution_timestamp(&item)? <= now.timestamp()? {
            let resource_id = attribute(&item, "resource_id")?;
            match by_resource
                .iter_mut()
                .find(|(known, _)| py_eq(known, &resource_id))
            {
                Some((_, group)) => group.push(item),
                None => by_resource.push((resource_id, vec![item])),
            }
        }
    }
    let mut active = Vec::new();
    for (_, group) in by_resource {
        let keys = group
            .iter()
            .map(execution_timestamp)
            .collect::<PyResult<Vec<_>>>()?;
        let Some(index) = first_extreme(&keys, true) else {
            continue;
        };
        let latest = &group[index];
        match duration(latest)? {
            None => active.push(latest.clone()),
            Some(item_duration) => {
                if timestamp_of(&end_time(latest, &item_duration)?)? > now.timestamp()? {
                    active.push(latest.clone());
                }
            }
        }
    }
    Ok(active)
}

/// `plan.get_next_instruction(now)`: the first instruction that starts after `now`, the
/// first of equal ones; `now` is `to_datetime()` where it is `None`.
///
/// # Errors
///
/// `AttributeError` for an item that is no instruction.
pub fn get_next_instruction(plan: &Value, now: Option<&DateTime>) -> PyResult<Option<Value>> {
    let now = resolve_now(now)?;
    let mut future = Vec::new();
    let mut keys = Vec::new();
    for item in instructions(plan)? {
        let key = execution_timestamp(&item)?;
        if key > now.timestamp()? {
            future.push(item);
            keys.push(key);
        }
    }
    Ok(first_extreme(&keys, false).map(|index| future.swap_remove(index)))
}

/// `plan.get_instructions_for_resource(resource_id)`: the instructions whose `resource_id`
/// equals it, in their order.
///
/// # Errors
///
/// `AttributeError` for an item that is no instruction.
pub fn get_instructions_for_resource(plan: &Value, resource_id: &Value) -> PyResult<Vec<Value>> {
    let mut found = Vec::new();
    for item in instructions(plan)? {
        if py_eq(&attribute(&item, "resource_id")?, resource_id) {
            found.push(item);
        }
    }
    Ok(found)
}
