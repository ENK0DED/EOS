//! Helpers of the declarations: the base configuration of the settings models, the
//! `json_schema_extra` dicts and access to the fields of a validated instance.

use std::sync::Arc;

use eos_pydantic::schema::{Config, FieldValidatorFn, ModelBuilder, ModelClass, ModelValidatorFn};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, ModelInstance, PyErrorValue, Value, py_eq};

/// `config/configabc.py:OHMRAKEL42_ALGORITHM_NAME`, the value of `str(ConfigScope.OHMRAKEL42)`.
pub const OHMRAKEL42: &str = "OHMRAKEL42";

/// `akkudoktoreos/core/pydantic.py:PydanticBaseModel.model_config`, which
/// `config/configabc.py:SettingsBaseModel` inherits.
#[must_use]
pub fn settings_base_config() -> Config {
    Config {
        arbitrary_types_allowed: true,
        use_enum_values: true,
        validate_assignment: true,
        ..Config::default()
    }
}

/// `SettingsBaseModel`: the configuration of `PydanticBaseModel` and its private attribute
/// `_uuid = PrivateAttr(default_factory=lambda: str(uuid.uuid4()))`, see [`instance_uuid`].
#[must_use]
pub fn settings_base(name: &str) -> ModelBuilder {
    settings_base_with(name, settings_base_config())
}

/// [`settings_base`] with another configuration (a class that sets `model_config`).
#[must_use]
pub fn settings_base_with(name: &str, config: Config) -> ModelBuilder {
    ModelBuilder::new(name)
        .config(config)
        .private_attr("_uuid", || Value::from(instance_uuid()))
}

/// The `_uuid` of a new instance: `str(uuid.uuid4())`, sixteen bytes of the random source
/// of the operating system with the version and variant bits of a version 4 UUID.
///
/// Python draws it for every instance: `BaseModel.__eq__` compares the private attributes,
/// so two instances are unequal unless they drew the same UUID, a chance of 2^-122 for two
/// given instances (122 random bits), and `exclude_defaults` keeps a field whose
/// `default_factory` builds a model.
///
/// `eos-pydantic` has no private attribute factory that can fail. Where Python's
/// `os.urandom` raises `OSError`, the port takes a UUID of a per-process counter instead,
/// in the low 8 bytes, of which the variant bits replace the top two: the counter UUIDs
/// repeat with a period of 2^62 draws (the counters 0 and 2^62 give the same UUID), and one
/// equals a random UUID with the same chance of 2^-122.
#[must_use]
pub fn instance_uuid() -> String {
    let mut bytes = [0u8; 16];
    if os_random(&mut bytes).is_err() {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        bytes[8..].copy_from_slice(&number.to_be_bytes());
    }
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// `os.urandom(len(buffer))`: fills the buffer from `/dev/urandom`.
///
/// # Errors
///
/// The `OSError` of opening or reading the file, with errno and text as Python writes them.
pub fn os_random(buffer: &mut [u8]) -> Result<(), PyErrorValue> {
    use std::io::Read;
    let os_error = |error: &std::io::Error, file: Option<&str>| {
        let text = error.to_string();
        let text = text
            .split(" (os error")
            .next()
            .unwrap_or(text.as_str())
            .to_owned();
        let message = match (error.raw_os_error(), file) {
            (Some(errno), Some(file)) => format!("[Errno {errno}] {text}: '{file}'"),
            (Some(errno), None) => format!("[Errno {errno}] {text}"),
            (None, _) => text,
        };
        PyErrorValue {
            class: "OSError".into(),
            message,
        }
    };
    let mut file = std::fs::File::open("/dev/urandom")
        .map_err(|error| os_error(&error, Some("/dev/urandom")))?;
    file.read_exact(buffer)
        .map_err(|error| os_error(&error, None))
}

/// A dict of str keys in the given order.
#[must_use]
pub fn str_dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

/// `[str(ConfigScope.OHMRAKEL42)]`, the `x-scope` of `json_schema_extra`.
#[must_use]
pub fn x_scope() -> Value {
    Value::List(vec![Value::from(OHMRAKEL42)])
}

/// A list of floats.
#[must_use]
pub fn floats(values: &[f64]) -> Value {
    Value::List(values.iter().map(|value| Value::Float(*value)).collect())
}

/// The list `[None, value]` of many `examples`.
#[must_use]
pub fn none_and(value: impl Into<Value>) -> Value {
    Value::List(vec![Value::None, value.into()])
}

/// The value of a field of a validated instance, `None` for a field it does not hold.
#[must_use]
pub fn field<'a>(model: &'a ModelInstance, name: &str) -> &'a Value {
    model.get(name).unwrap_or(&Value::None)
}

/// The instance of a model value.
#[must_use]
pub fn instance(value: &Value) -> Option<&ModelInstance> {
    match value {
        Value::Model(model) => Some(model),
        _ => None,
    }
}

/// A float field: a float, an int converted to float (an unvalidated int default such as
/// `min_charge_power_w = 50`), `None` for `None` and any other value.
#[must_use]
pub fn float_of(value: &Value) -> Option<f64> {
    match value {
        Value::Float(float) => Some(*float),
        Value::Int(int) => int.to_f64(),
        Value::Bool(flag) => Some(if *flag { 1.0 } else { 0.0 }),
        _ => None,
    }
}

/// An int field (`None` for `None`, a bool counts as 0 and 1, an int beyond 64 bits as
/// `None`).
#[must_use]
pub fn int_of(value: &Value) -> Option<i64> {
    match value {
        Value::Int(int) => int.as_i64(),
        Value::Bool(flag) => Some(i64::from(*flag)),
        _ => None,
    }
}

/// `ValueError(message)` of a validator.
#[must_use]
pub fn value_error(message: impl Into<String>) -> FnError {
    FnError::Value(message.into())
}

/// A field validator in mode `after` that does not need the validation info.
#[must_use]
pub fn after(
    func: impl Fn(&Value) -> Result<Value, FnError> + Send + Sync + 'static,
) -> FieldValidatorFn {
    FieldValidatorFn::After(Arc::new(move |value, _| func(value)))
}

/// A field validator in mode `before` that does not need the validation info.
#[must_use]
pub fn before(
    func: impl Fn(&Value) -> Result<Value, FnError> + Send + Sync + 'static,
) -> FieldValidatorFn {
    FieldValidatorFn::Before(Arc::new(move |value, _| func(value)))
}

/// A model validator in mode `after` that checks the instance and returns it unchanged.
#[must_use]
pub fn model_after(
    func: impl Fn(&ModelInstance) -> Result<(), FnError> + Send + Sync + 'static,
) -> ModelValidatorFn {
    ModelValidatorFn::After(Arc::new(move |model, _| match model {
        Value::Model(instance) => func(instance).map(|()| model.clone()),
        _ => Ok(model.clone()),
    }))
}

/// A model validator in mode `before` on the raw input.
#[must_use]
pub fn model_before(
    func: impl Fn(&Value) -> Result<Value, FnError> + Send + Sync + 'static,
) -> ModelValidatorFn {
    ModelValidatorFn::Before(Arc::new(move |value, _| func(value)))
}

/// `str.strip()` of Python: is the text empty after removing Unicode white space?
#[must_use]
pub fn is_blank(text: &str) -> bool {
    text.chars().all(eos_pvlib::pystr::is_python_space)
}

/// `str(x)` of a Python float, as an f-string writes it.
#[must_use]
pub fn float_str(value: f64) -> String {
    eos_pvlib::pystr::float_repr(value)
}

/// `str(x)` of a Python int or float value, as an f-string writes it.
#[must_use]
pub fn number_str(value: &Value) -> String {
    value.str()
}

/// The class names an error of the resolution can carry, for
/// `eos_numeric::PyException::class_name`, which returns a `&'static str`.
const KNOWN_CLASSES: [&str; 11] = [
    "OverflowError",
    "IndexError",
    "ZeroDivisionError",
    "TypeError",
    "RuntimeError",
    "KeyError",
    "AttributeError",
    "RecursionError",
    "BatteryResolutionError",
    "BatterySocRangeError",
    "InverterResolutionError",
];

/// The `&'static str` of a class name; a class not among the known ones reads `Exception`.
#[must_use]
pub fn static_class(class: &str) -> &'static str {
    KNOWN_CLASSES
        .iter()
        .chain(crate::profile::OS_ERROR_CLASSES.iter())
        .chain(crate::profile::VALUE_ERROR_CLASSES.iter())
        .find(|known| **known == class)
        .copied()
        .unwrap_or("Exception")
}

/// Drops a value container by container, without a stack frame per level of nesting (the
/// derived drop recurses into lists, tuples, sets and dicts). The values of `json.loads`
/// nest up to [`crate::pyjson::LOADS_DEPTH_LIMIT`] levels, a value from a caller without
/// limit.
pub fn drop_deep(value: Value) {
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Value::List(items)
            | Value::Tuple(items)
            | Value::Set(items)
            | Value::FrozenSet(items) => stack.extend(items),
            Value::Dict(dict) => {
                for (key, item) in dict.into_pairs() {
                    stack.push(key);
                    stack.push(item);
                }
            }
            _ => {}
        }
    }
}

/// A dict whose drop goes through [`drop_deep`]: for the copies of caller values that a
/// function builds and gives up on an error.
#[derive(Debug, Default)]
pub(crate) struct DeepDict(Dict);

impl DeepDict {
    /// Owns the dict.
    pub(crate) fn new(dict: Dict) -> Self {
        Self(dict)
    }

    /// The dict, for the caller to own.
    pub(crate) fn into_inner(mut self) -> Dict {
        std::mem::take(&mut self.0)
    }
}

impl std::ops::Deref for DeepDict {
    type Target = Dict;
    fn deref(&self) -> &Dict {
        &self.0
    }
}

impl std::ops::DerefMut for DeepDict {
    fn deref_mut(&mut self) -> &mut Dict {
        &mut self.0
    }
}

impl Drop for DeepDict {
    fn drop(&mut self) {
        drop_deep(Value::Dict(std::mem::take(&mut self.0)));
    }
}

/// A value whose drop goes through [`drop_deep`].
#[derive(Debug)]
pub(crate) struct DeepValue(pub(crate) Value);

impl Drop for DeepValue {
    fn drop(&mut self) {
        drop_deep(std::mem::replace(&mut self.0, Value::None));
    }
}

/// `dict[key] = value`: an equal key keeps its place and its key object, and the value it
/// held is dropped by [`drop_deep`] (`Dict::insert` drops it recursively).
pub fn set_item(dict: &mut Dict, key: Value, value: Value) {
    let mut value = Some(value);
    let mut rebuilt = Dict::new();
    for (existing, item) in std::mem::take(dict).into_pairs() {
        if value.is_some() && py_eq(&existing, &key) {
            drop_deep(item);
            rebuilt.insert(existing, value.take().unwrap_or(Value::None));
        } else {
            rebuilt.insert(existing, item);
        }
    }
    if let Some(value) = value {
        rebuilt.insert(key, value);
    }
    *dict = rebuilt;
}

/// A copy of a dict, its keys and values copied by [`clone_deep`]: Python's `dict(d)` and
/// `{**d, ...}` share the values, a derived `clone` copies them with a stack frame per
/// level.
#[must_use]
pub fn clone_dict_deep(dict: &Dict) -> Dict {
    let mut copy = Dict::new();
    for (key, value) in dict.iter() {
        copy.insert(clone_deep(key), clone_deep(value));
    }
    copy
}

/// A copy of a value, container by container, without a stack frame per level of nesting
/// (the derived `clone` recurses into lists, tuples, sets and dicts). The values of
/// `json.loads` nest up to [`crate::pyjson::LOADS_DEPTH_LIMIT`] levels, a value from a
/// caller without limit.
#[must_use]
pub fn clone_deep(value: &Value) -> Value {
    /// A container being copied: its kind, the copied items, the items still to copy.
    enum Open<'a> {
        List(Vec<Value>, std::slice::Iter<'a, Value>),
        Tuple(Vec<Value>, std::slice::Iter<'a, Value>),
        Set(Vec<Value>, std::slice::Iter<'a, Value>),
        FrozenSet(Vec<Value>, std::slice::Iter<'a, Value>),
        Dict(Dict, Vec<(&'a Value, &'a Value)>, Option<Value>),
    }
    fn open(value: &Value) -> Result<Open<'_>, Value> {
        match value {
            Value::List(items) => Ok(Open::List(Vec::with_capacity(items.len()), items.iter())),
            Value::Tuple(items) => Ok(Open::Tuple(Vec::with_capacity(items.len()), items.iter())),
            Value::Set(items) => Ok(Open::Set(Vec::with_capacity(items.len()), items.iter())),
            Value::FrozenSet(items) => Ok(Open::FrozenSet(
                Vec::with_capacity(items.len()),
                items.iter(),
            )),
            Value::Dict(dict) => {
                let mut pairs: Vec<(&Value, &Value)> = dict.iter().collect();
                pairs.reverse();
                Ok(Open::Dict(Dict::new(), pairs, None))
            }
            other => Err(other.clone()),
        }
    }
    let mut stack: Vec<Open<'_>> = match open(value) {
        Ok(container) => vec![container],
        Err(scalar) => return scalar,
    };
    let mut done: Option<Value> = None;
    loop {
        let Some(top) = stack.last_mut() else {
            return done.unwrap_or(Value::None);
        };
        if let Some(copied) = done.take() {
            match top {
                Open::List(items, _)
                | Open::Tuple(items, _)
                | Open::Set(items, _)
                | Open::FrozenSet(items, _) => items.push(copied),
                Open::Dict(dict, _, key) => {
                    if let Some(key) = key.take() {
                        dict.insert(key, copied);
                    }
                }
            }
        }
        let next = match top {
            Open::List(_, rest)
            | Open::Tuple(_, rest)
            | Open::Set(_, rest)
            | Open::FrozenSet(_, rest) => rest.next(),
            Open::Dict(_, pairs, key) => pairs.pop().map(|(item_key, item)| {
                // A key holds no dict, so this copy nests one level at most.
                *key = Some(clone_deep(item_key));
                item
            }),
        };
        match next {
            Some(item) => match open(item) {
                Ok(container) => stack.push(container),
                Err(scalar) => done = Some(scalar),
            },
            None => {
                done = match stack.pop() {
                    Some(Open::List(items, _)) => Some(Value::List(items)),
                    Some(Open::Tuple(items, _)) => Some(Value::Tuple(items)),
                    Some(Open::Set(items, _)) => Some(Value::Set(items)),
                    Some(Open::FrozenSet(items, _)) => Some(Value::FrozenSet(items)),
                    Some(Open::Dict(dict, _, _)) => Some(Value::Dict(dict)),
                    None => None,
                };
            }
        }
    }
}

/// `a == b` of Python for values that may nest deeply: lists, tuples and dicts compared
/// item by item without a stack frame per level, every other pair by [`py_eq`].
#[must_use]
pub fn py_eq_deep(a: &Value, b: &Value) -> bool {
    let mut pending: Vec<(&Value, &Value)> = vec![(a, b)];
    while let Some((a, b)) = pending.pop() {
        match (a, b) {
            (Value::List(x), Value::List(y)) | (Value::Tuple(x), Value::Tuple(y)) => {
                if x.len() != y.len() {
                    return false;
                }
                pending.extend(x.iter().zip(y.iter()).rev());
            }
            (Value::Dict(x), Value::Dict(y)) => {
                if x.len() != y.len() {
                    return false;
                }
                for (key, item) in x.iter() {
                    match y.get(key) {
                        Some(other) => pending.push((item, other)),
                        None => return false,
                    }
                }
            }
            _ => {
                if !py_eq(a, b) {
                    return false;
                }
            }
        }
    }
    true
}

/// The class a constructor declared for each injected service (a profile store, a warning
/// sink), keyed by the identity of the service.
///
/// A constructor that takes a service returns the same class for the same service, so an
/// instance validated through one call validates through the next; distinct services keep
/// distinct classes. An entry holds the service, so its address is never reused while the
/// entry lives.
pub(crate) struct ClassRegistry<S: ?Sized>(std::sync::Mutex<Vec<(Arc<S>, Arc<ModelClass>)>>);

impl<S: ?Sized> ClassRegistry<S> {
    /// An empty registry.
    pub(crate) const fn new() -> Self {
        Self(std::sync::Mutex::new(Vec::new()))
    }

    /// The class of `service`, declared by `declare` on the first call for it.
    pub(crate) fn class(
        &self,
        service: &Arc<S>,
        declare: impl FnOnce() -> Arc<ModelClass>,
    ) -> Arc<ModelClass> {
        let mut entries = self
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((_, class)) = entries
            .iter()
            .find(|(known, _)| Arc::ptr_eq(known, service))
        {
            return Arc::clone(class);
        }
        let class = declare();
        entries.push((Arc::clone(service), Arc::clone(&class)));
        class
    }
}
