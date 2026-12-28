//! Helpers of the declarations: the base configuration of the settings models, the
//! `json_schema_extra` dicts and access to the fields of a validated instance.

use std::sync::Arc;

use eos_pydantic::schema::{Config, FieldValidatorFn, ModelBuilder, ModelClass, ModelValidatorFn};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, ModelInstance, PyErrorValue, Value};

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
        .subclass_of(eos_commonsettings::configabc::settings_base_model())
        .config(config)
        .try_private_attr("_uuid", || instance_uuid().map(Value::from))
}

/// The `_uuid` of a new instance: `str(uuid.uuid4())`, sixteen bytes of the random source
/// of the operating system with the version and variant bits of a version 4 UUID.
///
/// Python draws it for every instance: `BaseModel.__eq__` compares the private attributes,
/// so two instances are unequal unless they drew the same UUID, a chance of 2^-122 for two
/// given instances (122 random bits), and `exclude_defaults` keeps a field whose
/// `default_factory` builds a model.
///
/// # Errors
///
/// The `OSError` of a random source that cannot be read: `os.urandom` raises it, and the
/// validation or `model_construct` that creates the instance with it.
pub fn instance_uuid() -> Result<String, PyErrorValue> {
    let mut bytes = [0u8; 16];
    os_random(&mut bytes)?;
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    Ok(format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    ))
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
/// held is dropped by [`drop_deep`] (the derived drop of `Dict::insert` recurses).
pub fn set_item(dict: &mut Dict, key: Value, value: Value) {
    if dict.get_mut(&key).is_some() {
        if let Some(old) = dict.replace(&key, value) {
            drop_deep(old);
        }
    } else {
        dict.insert(key, value);
    }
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

/// The battery and appliance before validators accept the normal EOS date inputs. A time
/// without zone is local time at the site (`to_site_datetime` of `config/configabc.py`).
pub(crate) fn transform_to_datetime(value: &Value) -> Result<Value, FnError> {
    use eos_pydantic_time::value::{fn_error, to_input};
    use eos_time::datetimeutil::{Input, to_wall_datetime};

    if matches!(value, Value::None) {
        return Ok(Value::None);
    }
    let input = to_input(value)
        .ok_or_else(|| value_error(format!("Unsupported date input type: {}", value.repr())))?;
    let zone = eos_commonsettings::runtime::site_timezone()
        .map_err(FnError::Other)?
        .map_or(Input::None, Input::Str);
    to_wall_datetime(&input, &zone)
        .map(eos_pydantic_time::objects::from_datetime)
        .map_err(|error| fn_error(&error))
}
