//! `akkudoktoreos/measurement/household.py`: the household balance models.
//!
//! Both are plain pydantic `BaseModel`s with `extra="forbid"`, no `SettingsBaseModel`.

use std::sync::Arc;

use eos_coremodel::pydantic::{is_base_model, model_hash};
use eos_coremodel::pyhash::tuple_hash;
use eos_pydantic::schema::{
    Config, Extra, Field, ModelBuilder, ModelClass, ModelValidatorFn, Type,
};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{PyErrorValue, Value, py_hash, try_py_eq};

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

/// The start of the message of a `KeyError` whose argument `repr` cannot write: the class
/// and message of the exception `repr` raised follow (`<class>: <message>`). Python keeps
/// the `KeyError`; only `str()` of it, which is `repr` of the argument, raises.
pub const UNFORMATTED_ARGUMENT: &str = "the argument cannot be formatted: ";

/// A Python exception of the validators, which leaves the validation as it is.
fn py_error(class: &str, message: String) -> FnError {
    FnError::Other(PyErrorValue {
        class: class.to_owned(),
        message,
    })
}

/// `iter(value)` of Python, as a list of the items: the items of a list, tuple or set, the
/// keys of a dict, the characters of a str (also of a str enum member), the ints of bytes,
/// the `(name, value)` tuples of a model (`BaseModel.__iter__`: fields, then extras) and
/// the items of an extension object that iterates
/// ([`eos_pydantic::value::ExtObject::sequence_items`]).
///
/// # Errors
///
/// `TypeError: '<type>' object is not iterable` for any other value.
pub(crate) fn py_iter(value: &Value) -> Result<Vec<Value>, FnError> {
    // An iterable of another package (`Samples`, a numpy array): its items.
    if let Value::Ext(ext) = value
        && let Some(items) = ext.0.sequence_items()
    {
        return Ok(items);
    }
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
        // `BaseModel.__iter__`: the `__dict__` without the names that start with an
        // underscore (an attribute set on the instance), then `__pydantic_extra__`.
        Value::Model(model) => Ok(model
            .dict
            .iter()
            .filter(|(name, _)| !name.starts_with('_'))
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

/// `hash(value)` of Python: `Some` hash where the port computes it (an EOS model by its
/// `_uuid`), `None` where it does not (an extension object without [`eos_pydantic::value::ExtObject::py_hash`], a frozen
/// plain model, a tuple that holds one).
///
/// Tuples and the fields of frozen models are walked with a stack of frames on the heap,
/// not by recursion, so that a value nested deeper than the stack of the thread holds
/// (15,000 one-tuples, which Python hashes) is hashed as well.
///
/// # Errors
///
/// `TypeError: unhashable type: '<type>'` of the first list, dict, set or model that is
/// not frozen, in the order `hash` meets it.
pub(crate) fn py_hash_of(value: &Value) -> Result<Option<i64>, FnError> {
    /// An open tuple (or frozen model): its items, the hashes of the items done so far,
    /// and whether its own hash is computed from them (`false` for a model).
    struct Frame<'a> {
        items: Vec<&'a Value>,
        lanes: Vec<Option<i64>>,
        tuple: bool,
    }
    let mut frames = vec![Frame {
        items: vec![value],
        lanes: Vec::new(),
        tuple: false,
    }];
    loop {
        let Some(frame) = frames.last_mut() else {
            return Ok(None);
        };
        let Some(item) = frame.items.get(frame.lanes.len()).copied() else {
            let done = frames.pop().expect("an open frame");
            let hash = if done.tuple {
                done.lanes
                    .into_iter()
                    .collect::<Option<Vec<i64>>>()
                    .map(|lanes| tuple_hash(&lanes))
            } else if done.items.len() == 1 && frames.is_empty() {
                // The value itself, in the frame that holds it.
                done.lanes.into_iter().next().flatten()
            } else {
                None
            };
            match frames.last_mut() {
                Some(outer) => outer.lanes.push(hash),
                None => return Ok(hash),
            }
            continue;
        };
        match item {
            Value::Tuple(items) => frames.push(Frame {
                items: items.iter().collect(),
                lanes: Vec::with_capacity(items.len()),
                tuple: true,
            }),
            Value::List(_) | Value::Dict(_) | Value::Set(_) => {
                return Err(unhashable(&item.type_name()));
            }
            // `PydanticBaseModel.__hash__` (`core/pydantic.py`): `hash(self._uuid)`, also in
            // a tuple; the plain household models keep `BaseModel`'s `__hash__ = None`.
            Value::Model(model) if is_base_model(&model.class) => {
                frame.lanes.push(Some(
                    model_hash(item).map_err(|error| py_error(error.class, error.message))?,
                ));
            }
            Value::Model(model) if !model.class.config.frozen => {
                return Err(unhashable(&model.class.name));
            }
            // pydantic's `hash_func` of a frozen model hashes its field values, which the
            // port does not compute: only whether they have a hash.
            Value::Model(model) => frames.push(Frame {
                items: model
                    .dict
                    .iter()
                    .filter(|(name, _)| model.class.field(name).is_some())
                    .map(|(_, value)| value)
                    .collect(),
                lanes: Vec::new(),
                tuple: false,
            }),
            other => frame.lanes.push(py_hash(other)),
        }
    }
}

/// `TypeError: unhashable type: '<kind>'`.
fn unhashable(kind: &str) -> FnError {
    py_error("TypeError", format!("unhashable type: '{kind}'"))
}

// JOIN (eos-pydantic try_py_set): the last round of eos-pydantic adds `value::try_py_set`,
// which this base does not have; this is the smallest set the validators need.
/// A Python `set` as `validate_topology` builds and reads it: each value is hashed when it
/// is added or looked up ([`py_hash_of`]) and compared with `==` to the members of the same
/// hash, the member first (`setobject.c`), in the order they were added; an exception of
/// `==` propagates. Where the port computes no hash (`None`), the value is compared with
/// every member. CPython visits the members of one hash in the order of its table, which
/// is the order they were added in.
struct PySet {
    members: Vec<(Value, Option<i64>)>,
}

impl PySet {
    /// `set()`.
    fn new() -> Self {
        Self {
            members: Vec::new(),
        }
    }

    /// `{"a", "b", ...}`.
    fn of_strs(items: &[&str]) -> Self {
        Self {
            members: items
                .iter()
                .map(|item| (Value::from(*item), py_hash(&Value::from(*item))))
                .collect(),
        }
    }

    /// `len(set)`.
    fn len(&self) -> usize {
        self.members.len()
    }

    /// `set.add(value)`.
    ///
    /// # Errors
    ///
    /// The `TypeError` of a value without a hash, the exception of `==`.
    fn add(&mut self, value: Value) -> Result<(), FnError> {
        let hash = py_hash_of(&value)?;
        if !self.find(&value, hash)? {
            self.members.push((value, hash));
        }
        Ok(())
    }

    /// Whether a member of hash `hash` is `== value`.
    fn find(&self, value: &Value, hash: Option<i64>) -> Result<bool, FnError> {
        for (member, member_hash) in &self.members {
            if let (Some(hash), Some(member_hash)) = (hash, *member_hash)
                && hash != member_hash
            {
                continue;
            }
            if try_py_eq(member, value).map_err(raised_in_validator)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// `set <= other`: false for a larger set without a comparison, else each member in
    /// `other`.
    fn is_subset(&self, other: &Self) -> Result<bool, FnError> {
        if self.len() > other.len() {
            return Ok(false);
        }
        for (member, hash) in &self.members {
            if !other.find(member, *hash)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// `set - other`: the members not in `other`.
    fn difference(self, other: &Self) -> Result<Self, FnError> {
        let mut rest = Self::new();
        for (member, hash) in self.members {
            if !other.find(&member, hash)? {
                rest.members.push((member, hash));
            }
        }
        Ok(rest)
    }
}

/// An exception raised in the validator: a `ValueError` becomes a `value_error`, every
/// other exception propagates.
fn raised_in_validator(error: PyErrorValue) -> FnError {
    if error.class == "ValueError" {
        FnError::Value(error.message)
    } else {
        FnError::Other(error)
    }
}

/// `len(set(values))`.
fn distinct(values: Vec<Value>) -> Result<usize, FnError> {
    let mut set = PySet::new();
    for value in values {
        set.add(value)?;
    }
    Ok(set.len())
}

/// `[getattr(item, name) for item in items]`.
fn attributes(items: &[Value], name: &str) -> Result<Vec<Value>, FnError> {
    items
        .iter()
        .map(|item| py_getattr(item, name).cloned())
        .collect()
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
/// Iteration, attribute access, hashing, the comparisons of the sets ([`PySet`]) and the
/// lookup raise as in Python: `TypeError` of an input that is not iterable or a value
/// without hash, `AttributeError` of an item that is no model with the field, the
/// exception of `==` (a `ValueError` as a `value_error`), `KeyError` of another topology
/// (its message the `repr`).
fn validate_topology(instance: &Value) -> Result<(), FnError> {
    let inputs = py_iter(py_getattr(instance, "inputs")?)?;
    let keys = attributes(&inputs, "key")?;
    let branches = attributes(&py_iter(py_getattr(instance, "inputs")?)?, "branch")?;
    if keys.len() != distinct(keys.clone())? || branches.len() != distinct(branches.clone())? {
        return Err(FnError::Value(
            "Duplicate measurement key or physical branch in household balance.".into(),
        ));
    }
    // `{item.role for item in self.inputs}` adds each role as it reads it: a role without
    // a hash raises before the next input is read.
    let mut roles = PySet::new();
    for item in py_iter(py_getattr(instance, "inputs")?)? {
        roles.add(py_getattr(&item, "role")?.clone())?;
    }
    let roles = roles.difference(&PySet::of_strs(&["ev", "device"]))?;
    let topology = py_getattr(instance, "topology")?;
    // The lookup of the dict compares the keys of the same hash with the topology.
    let hash = py_hash_of(topology)?;
    let mut allowed: Option<&[&str]> = None;
    for (name, roles) in [
        ("direct", &["site"][..]),
        ("separate_ac", &["grid", "pv", "battery"][..]),
        ("hybrid_ac", &["grid", "inverter", "pv"][..]),
    ] {
        let key = Value::from(name);
        if hash.is_some_and(|hash| py_hash(&key) != Some(hash)) {
            continue;
        }
        if try_py_eq(&key, topology).map_err(raised_in_validator)? {
            allowed = Some(roles);
            break;
        }
    }
    let Some(allowed) = allowed else {
        // `str(KeyError(topology))` is `repr(topology)`, which can raise (past 4300 digits,
        // nested past the recursion limit): the `KeyError` stays, with the exception of
        // `repr` after `UNFORMATTED_ARGUMENT`.
        let message = topology.try_repr().unwrap_or_else(|failure| {
            format!(
                "{UNFORMATTED_ARGUMENT}{}: {}",
                failure.class, failure.message
            )
        });
        return Err(py_error("KeyError", message));
    };
    let equals = |name: &str| try_py_eq(topology, &Value::from(name)).map_err(raised_in_validator);
    let mut required = PySet::of_strs(&[if equals("direct")? { "site" } else { "grid" }]);
    if equals("hybrid_ac")? {
        required.add(Value::from("inverter"))?;
    }
    if !required.is_subset(&roles)? || !roles.is_subset(&PySet::of_strs(allowed))? {
        return Err(FnError::Value(
            "Inputs do not match the selected AC topology.".into(),
        ));
    }
    Ok(())
}
