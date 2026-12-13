//! `akkudoktoreos/measurement/household.py`: the household balance models.
//!
//! Both are plain pydantic `BaseModel`s with `extra="forbid"`, no `SettingsBaseModel`.

use std::sync::Arc;

use eos_pydantic::schema::{
    Config, Extra, Field, ModelBuilder, ModelClass, ModelValidatorFn, Type,
};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{PyErrorValue, Value, py_eq, py_set, unhashable_type};

/// `class <name>(BaseModel)` with `model_config = ConfigDict(extra="forbid")`.
fn forbid_model(name: &str, doc: &str) -> ModelBuilder {
    ModelBuilder::new(name)
        .module("akkudoktoreos.measurement.household")
        .doc(doc)
        .config(Config {
            extra: Extra::Forbid,
            ..Config::default()
        })
}

/// A `Literal` of strs.
pub(crate) fn str_literal(items: &[&str]) -> Type {
    Type::Literal(items.iter().map(|item| Value::from(*item)).collect())
}

// WAITING (eos-pydantic): serializer warnings. A dump of an input whose `key` was set to a
// non-str (no `validate_assignment`) writes the value and warns
// `PydanticSerializationUnexpectedValue` in Python; `eos_pydantic::serialize` writes the
// same value without the warning (`measurement/dump`, the household with key 17).
/// `household.py:HouseholdInput`.
#[must_use]
pub fn household_input() -> Arc<ModelClass> {
    forbid_model(
        "HouseholdInput",
        "A non-overlapping AC branch; polarity normalizes the sensor's sign.",
    )
    .field("key", Type::Str, Field::required())
    .field("branch", Type::Str, Field::required().min_length(1))
    .field(
        "role",
        str_literal(&["site", "grid", "pv", "battery", "inverter", "ev", "device"]),
        Field::required(),
    )
    .field(
        "polarity",
        Type::Literal(vec![Value::from(-1_i64), Value::from(1_i64)]),
        Field::default(Value::from(1_i64)),
    )
    .build()
}

/// `household.py:HouseholdSettings`.
#[must_use]
pub fn household_settings(input: &Arc<ModelClass>) -> Arc<ModelClass> {
    forbid_model(
        "HouseholdSettings",
        "Fixed topology, never user-supplied executable balance expressions.\n\nGrid \
         import, PV production and battery/inverter discharge are positive.\nEV/device \
         inputs are positive consumption, subtracted only from derived loads.",
    )
    .field(
        "topology",
        str_literal(&["direct", "separate_ac", "hybrid_ac"]),
        Field::required(),
    )
    .field(
        "inputs",
        Type::list(Type::Model(Arc::clone(input))),
        Field::required().min_length(1),
    )
    .model_validator(
        "validate_topology",
        ModelValidatorFn::After(Arc::new(|instance, _| {
            validate_topology(instance)?;
            Ok(instance.clone())
        })),
    )
    .build()
}

/// A Python exception of the validators, which leaves the validation as it is.
fn py_error(class: &str, message: String) -> FnError {
    FnError::Other(PyErrorValue {
        class: class.to_owned(),
        message,
    })
}

/// `iter(value)` of Python, as a list of the items: the items of a list, tuple or set, the
/// keys of a dict, the characters of a str (also of a str enum member), the ints of bytes,
/// and the `(name, value)` tuples of a model (`BaseModel.__iter__`: fields, then extras).
///
/// # Errors
///
/// `TypeError: '<type>' object is not iterable` for any other value.
pub(crate) fn py_iter(value: &Value) -> Result<Vec<Value>, FnError> {
    if let Some(text) = value.as_str_like() {
        return Ok(text.chars().map(|c| Value::Str(c.to_string())).collect());
    }
    match value {
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            Ok(items.clone())
        }
        Value::Dict(dict) => Ok(dict.iter().map(|(key, _)| key.clone()).collect()),
        Value::Bytes(bytes) => Ok(bytes
            .iter()
            .map(|byte| Value::from(i64::from(*byte)))
            .collect()),
        Value::Model(model) => Ok(model
            .dict
            .iter()
            .chain(model.extra.iter().flatten())
            .map(|(name, value)| Value::Tuple(vec![Value::from(name.as_str()), value.clone()]))
            .collect()),
        other => Err(py_error(
            "TypeError",
            format!("'{}' object is not iterable", other.type_name()),
        )),
    }
}

/// `getattr(value, name)` of Python for the attributes the validators read: a field or
/// extra of a model.
///
/// # Errors
///
/// `AttributeError: '<type>' object has no attribute '<name>'`.
pub(crate) fn py_getattr<'a>(value: &'a Value, name: &str) -> Result<&'a Value, FnError> {
    match value {
        Value::Model(model) => model.getattr(name).map_err(FnError::Other),
        other => Err(py_error(
            "AttributeError",
            format!("'{}' object has no attribute '{name}'", other.type_name()),
        )),
    }
}

/// `hash(value)` succeeds.
///
/// # Errors
///
/// `TypeError: unhashable type: '<type>'`.
fn check_hashable(value: &Value) -> Result<(), FnError> {
    match unhashable_type(value) {
        Some(kind) => Err(py_error("TypeError", format!("unhashable type: '{kind}'"))),
        None => Ok(()),
    }
}

/// `set(values)`: the distinct values under Python's hash and `==`.
///
/// # Errors
///
/// The `TypeError` of the first value without a hash, as adding it raises.
fn py_set_of(values: &[Value]) -> Result<Vec<Value>, FnError> {
    for value in values {
        check_hashable(value)?;
    }
    Ok(py_set(values.to_vec()))
}

/// `[getattr(item, name) for item in items]`.
fn attributes(items: &[Value], name: &str) -> Result<Vec<Value>, FnError> {
    items
        .iter()
        .map(|item| py_getattr(item, name).cloned())
        .collect()
}

/// `value in {members}` of a set of strs, for a hashable `value`.
fn in_strs(value: &Value, members: &[&str]) -> bool {
    members
        .iter()
        .any(|member| py_eq(value, &Value::from(*member)))
}

/// `validate_topology`: unique keys and branches, and the roles of the topology, with the
/// values as they are (an instance changed by assignment is validated as it holds them):
///
/// ```python
/// keys = [item.key for item in self.inputs]
/// branches = [item.branch for item in self.inputs]
/// if len(keys) != len(set(keys)) or len(branches) != len(set(branches)):
///     raise ValueError("Duplicate measurement key or physical branch in household balance.")
/// roles = {item.role for item in self.inputs} - {"ev", "device"}
/// allowed = {"direct": {"site"}, "separate_ac": {"grid", "pv", "battery"},
///            "hybrid_ac": {"grid", "inverter", "pv"}}[self.topology]
/// required = {"site"} if self.topology == "direct" else {"grid"}
/// if self.topology == "hybrid_ac":
///     required.add("inverter")
/// if not required <= roles or not roles <= allowed:
///     raise ValueError("Inputs do not match the selected AC topology.")
/// ```
///
/// Iteration, attribute access, hashing and the lookup raise as in Python: `TypeError` of
/// an input that is not iterable or a value without hash, `AttributeError` of an item that
/// is no model with the field, `KeyError` of another topology (its message the `repr`).
fn validate_topology(instance: &Value) -> Result<(), FnError> {
    let inputs = py_iter(py_getattr(instance, "inputs")?)?;
    let keys = attributes(&inputs, "key")?;
    let branches = attributes(&py_iter(py_getattr(instance, "inputs")?)?, "branch")?;
    if keys.len() != py_set_of(&keys)?.len() || branches.len() != py_set_of(&branches)?.len() {
        return Err(FnError::Value(
            "Duplicate measurement key or physical branch in household balance.".into(),
        ));
    }
    let roles: Vec<Value> = py_set_of(&attributes(
        &py_iter(py_getattr(instance, "inputs")?)?,
        "role",
    )?)?
    .into_iter()
    .filter(|role| !in_strs(role, &["ev", "device"]))
    .collect();
    let topology = py_getattr(instance, "topology")?;
    check_hashable(topology)?;
    let allowed: &[&str] = if py_eq(topology, &Value::from("direct")) {
        &["site"]
    } else if py_eq(topology, &Value::from("separate_ac")) {
        &["grid", "pv", "battery"]
    } else if py_eq(topology, &Value::from("hybrid_ac")) {
        &["grid", "inverter", "pv"]
    } else {
        return Err(py_error(
            "KeyError",
            topology.try_repr().map_err(FnError::Other)?,
        ));
    };
    let mut required = vec![if py_eq(topology, &Value::from("direct")) {
        "site"
    } else {
        "grid"
    }];
    if py_eq(topology, &Value::from("hybrid_ac")) {
        required.push("inverter");
    }
    let has = |role: &str| roles.iter().any(|item| py_eq(item, &Value::from(role)));
    if !required.iter().all(|role| has(role)) || !roles.iter().all(|role| in_strs(role, allowed)) {
        return Err(FnError::Value(
            "Inputs do not match the selected AC topology.".into(),
        ));
    }
    Ok(())
}
