//! `akkudoktoreos/measurement/household.py`: the household balance models.
//!
//! Both are plain pydantic `BaseModel`s with `extra="forbid"`, no `SettingsBaseModel`.

use std::collections::HashSet;
use std::sync::Arc;

use eos_pydantic::schema::{
    Config, Extra, Field, ModelBuilder, ModelClass, ModelValidatorFn, Type,
};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;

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

/// The str field `name` of the model `item`.
fn str_field<'a>(item: &'a Value, name: &str) -> &'a str {
    match item {
        Value::Model(item) => match item.get(name) {
            Some(Value::Str(text)) => text,
            _ => "",
        },
        _ => "",
    }
}

/// `validate_topology`: unique keys and branches, and the roles of the topology.
///
/// ```python
/// roles = {item.role for item in self.inputs} - {"ev", "device"}
/// allowed = {"direct": {"site"}, "separate_ac": {"grid", "pv", "battery"},
///            "hybrid_ac": {"grid", "inverter", "pv"}}[self.topology]
/// required = {"site"} if self.topology == "direct" else {"grid"}
/// if self.topology == "hybrid_ac":
///     required.add("inverter")
/// if not required <= roles or not roles <= allowed:
///     raise ValueError("Inputs do not match the selected AC topology.")
/// ```
fn validate_topology(instance: &Value) -> Result<(), FnError> {
    let Value::Model(settings) = instance else {
        return Ok(());
    };
    let inputs: &[Value] = match settings.get("inputs") {
        Some(Value::List(inputs)) => inputs,
        _ => &[],
    };
    let unique = |name: &str| {
        let values: Vec<&str> = inputs.iter().map(|item| str_field(item, name)).collect();
        values.iter().collect::<HashSet<_>>().len() == values.len()
    };
    if !unique("key") || !unique("branch") {
        return Err(FnError::Value(
            "Duplicate measurement key or physical branch in household balance.".into(),
        ));
    }
    let roles: HashSet<&str> = inputs
        .iter()
        .map(|item| str_field(item, "role"))
        .filter(|role| !matches!(*role, "ev" | "device"))
        .collect();
    let topology = match settings.get("topology") {
        Some(Value::Str(topology)) => topology.as_str(),
        _ => "",
    };
    let (allowed, required): (&[&str], &[&str]) = match topology {
        "direct" => (&["site"], &["site"]),
        "separate_ac" => (&["grid", "pv", "battery"], &["grid"]),
        _ => (&["grid", "inverter", "pv"], &["grid", "inverter"]),
    };
    if !required.iter().all(|role| roles.contains(role))
        || !roles.iter().all(|role| allowed.contains(role))
    {
        return Err(FnError::Value(
            "Inputs do not match the selected AC topology.".into(),
        ));
    }
    Ok(())
}
