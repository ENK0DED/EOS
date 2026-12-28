//! `optimization/optimization.py`: `TerminalValueMode`, the translation of the settings of
//! former releases (`planning_setting_path`, `normalize_optimization_settings` and the
//! functions it calls) and `OptimizationCommonSettings`.
//!
//! `OptimizationSolution` is not ported: its fields hold dates and data frames.
//!
//! DATE FIELDS WAITING: `OptimizationSolution`, a `PydanticBaseModel` with the fields
//! - `id: str = Field(...)`
//! - `generated_at: DateTime = Field(...)`
//! - `comment: Optional[str] = None`
//! - `valid_from: Optional[DateTime] = None`
//! - `valid_until: Optional[DateTime] = None`
//! - `total_losses_energy_wh: float` (required)
//! - `total_revenues_amt: float` (required)
//! - `total_costs_amt: float` (required)
//! - `fitness_score: set[float]` (required)
//! - `prediction: PydanticDateTimeDataFrame` (required)
//! - `solution: PydanticDateTimeDataFrame` (required)

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use eos_pydantic::adapter::TypeAdapter;
use eos_pydantic::model::{self, Error, ValidateOptions};
use eos_pydantic::schema::{Field, FieldValidatorFn, Meta, ModelClass, ModelValidatorFn, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{
    Dict, EnumClass, EnumKind, Int, ModelInstance, PyErrorValue, Value, bytes_repr,
    int_of_whole_float, try_py_eq,
};
use eos_time::pystr;
use num_bigint::BigInt;

use crate::configabc::{settings_model, str_enum};
use crate::extra;
use crate::runtime;
use crate::searchsettings::search_common_settings;

/// The module of the classes.
pub const MODULE: &str = "akkudoktoreos.optimization.optimization";

/// `class TerminalValueMode(StrEnum)`.
#[must_use]
pub fn terminal_value_mode() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| str_enum("TerminalValueMode", &["AUTO", "FIXED"]))
}

/// `class GridInterpolatorBackend(StrEnum)` of `utils/gridinterpolator.py`, as the field
/// `self_consumption_interpolator` validates it.
#[must_use]
pub fn grid_interpolator_backend() -> &'static Arc<EnumClass> {
    static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        EnumClass::new(
            "GridInterpolatorBackend",
            EnumKind::StrEnum,
            vec![
                ("SCIPY", Value::from("scipy")),
                ("NUMPY", Value::from("numpy")),
            ],
        )
    })
}

/// `FORMER_PLANNING_FIELDS`: the fields of `genetic` and `genetic0` that are fields of the
/// optimization now.
pub const FORMER_PLANNING_FIELDS: [&str; 8] = [
    "interval_sec",
    "horizon_hours",
    "tail_horizon_hours",
    "measurement_max_age_seconds",
    "terminal_value_mode",
    "terminal_value_euro_per_kwh",
    "terminal_value_window_hours",
    "penalties",
];

/// `GENETIC0_MEASUREMENT_MAX_AGE_SECONDS`: GENETIC0 used a SoC measurement of up to 24 h
/// ago.
pub const GENETIC0_MEASUREMENT_MAX_AGE_SECONDS: i64 = 86400;

/// `planning_setting_path(path)`: the path of a former setting that still plans
/// (`optimization/genetic/<field of FORMER_PLANNING_FIELDS>...` and
/// `optimization/genetic0/penalties...`) below `optimization`; any other path unchanged.
#[must_use]
pub fn planning_setting_path(path: &str) -> String {
    let keys: Vec<&str> = path.trim_matches('/').split('/').collect();
    if keys.len() >= 3 && keys[0] == "optimization" {
        let moved = (keys[1] == "genetic" && FORMER_PLANNING_FIELDS.contains(&keys[2]))
            || (keys[1] == "genetic0" && keys[2] == "penalties");
        if moved {
            let mut parts = vec!["optimization"];
            parts.extend_from_slice(&keys[2..]);
            return parts.join("/");
        }
    }
    path.to_owned()
}

/// `Optional[Annotated[int, Field(ge=bound)]]`.
fn optional_int_ge(bound: i64) -> Type {
    Type::optional(Type::annotated(
        Type::Int,
        vec![Meta::Ge(Value::from(bound))],
    ))
}

/// `FORMER_SEARCH_SETTINGS`: the former settings without effect by their path below
/// `optimization`, with the annotation 0.4.0rc3 checked them with, in the order of the
/// reference's dict.
#[must_use]
pub fn former_search_settings() -> Vec<(&'static str, Type)> {
    vec![
        (
            "algorithm",
            Type::Literal(vec![
                Value::from("GENETIC"),
                Value::from("GENETIC0"),
                Value::from("OHMRAKEL42"),
            ]),
        ),
        ("genetic/individuals", optional_int_ge(10)),
        ("genetic/generations", optional_int_ge(10)),
        ("genetic/seed", optional_int_ge(0)),
        ("genetic/fitness_cache_max_entries", optional_int_ge(0)),
        ("genetic/workers", optional_int_ge(1)),
        ("genetic/pin_workers", Type::Bool),
        ("genetic0/individuals", optional_int_ge(10)),
        ("genetic0/generations", optional_int_ge(10)),
        ("genetic0/seed", optional_int_ge(0)),
    ]
}

/// `_ignored_search_settings`: the paths whose warning was logged, in this process.
static IGNORED_SEARCH_SETTINGS: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// Returns `sorted(_ignored_search_settings)`.
#[must_use]
pub fn ignored_search_settings() -> Vec<String> {
    let set = IGNORED_SEARCH_SETTINGS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    set.iter().cloned().collect()
}

/// Replaces the content of `_ignored_search_settings` with `paths`.
pub fn set_ignored_search_settings(paths: impl IntoIterator<Item = String>) {
    let mut set = IGNORED_SEARCH_SETTINGS
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    set.clear();
    set.extend(paths);
}

/// An exception of the class `class` with the message `message`.
fn raised(class: &str, message: impl Into<String>) -> Error {
    Error::Raised(PyErrorValue {
        class: class.to_owned(),
        message: message.into(),
    })
}

/// The typed error `Unported`: a value the port does not handle as the reference does.
fn unported(message: impl Into<String>) -> Error {
    raised("Unported", message)
}

/// `ignore_former_search_setting(path, value)`: checks `value` with the rule of `path` in
/// `FORMER_SEARCH_SETTINGS` and logs once per path, unless the value is `None` or
/// `"OHMRAKEL42"`, that the setting has no effect.
///
/// # Errors
///
/// The `ValidationError` of a value 0.4.0rc3 refused, `KeyError(path)` for a path without
/// rule.
pub fn ignore_former_search_setting(path: &str, value: &Value) -> Result<(), Error> {
    let Some((_, annotation)) = former_search_settings()
        .into_iter()
        .find(|(known, _)| *known == path)
    else {
        return Err(raised("KeyError", pystr::repr(path)));
    };
    TypeAdapter::try_new(&annotation)
        .map_err(Error::Raised)?
        .validate_python(value, ValidateOptions::default())?;
    // `value in (None, "OHMRAKEL42")`: identity or `item == value`, item by item.
    let without_effect = matches!(value, Value::None)
        || try_py_eq(&Value::None, value).map_err(Error::Raised)?
        || try_py_eq(&Value::from("OHMRAKEL42"), value).map_err(Error::Raised)?;
    if without_effect {
        return Ok(());
    }
    {
        let mut set = IGNORED_SEARCH_SETTINGS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if !set.insert(path.to_owned()) {
            return Ok(());
        }
    }
    runtime::log(
        "WARNING",
        &format!(
            "Configuration: optimization/{path} is ignored. It has no effect, as OHMRAKEL42 is \
             always used. See optimization/search for the settings of its search."
        ),
    );
    Ok(())
}

/// `bool(value)` of Python.
///
/// # Errors
///
/// The typed error `Unported` for an object of an extension type.
fn truthy(value: &Value) -> Result<bool, Error> {
    Ok(match value {
        Value::None => false,
        Value::Bool(flag) => *flag,
        Value::Int(int) => !int.is_zero(),
        Value::Float(number) => *number != 0.0,
        Value::Str(text) => !text.is_empty(),
        Value::Bytes(bytes) => !bytes.is_empty(),
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            !items.is_empty()
        }
        Value::Dict(dict) => !dict.is_empty(),
        Value::Enum(member) => match member.class.kind {
            EnumKind::Plain => true,
            _ => truthy(member.value())?,
        },
        Value::Model(_) | Value::Exception(_) => true,
        Value::Ext(_) => {
            return Err(unported(format!(
                "bool() of a {} object",
                value.type_name()
            )));
        }
    })
}

/// `name in container` of Python for a str `name`.
///
/// # Errors
///
/// The `TypeError` of a container that does not hold strs, the typed error `Unported` for
/// an enum member that is no str and an object of an extension type.
fn contains_str(container: &Value, name: &str) -> Result<bool, Error> {
    let key = Value::from(name);
    if let Some(text) = container.as_str_like() {
        return Ok(text.contains(name));
    }
    match container {
        Value::Dict(dict) => Ok(dict.get(&key).is_some()),
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            for item in items {
                if try_py_eq(item, &key).map_err(Error::Raised)? {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        Value::Bytes(_) => Err(raised(
            "TypeError",
            "a bytes-like object is required, not 'str'",
        )),
        // `BaseModel.__iter__` yields `(name, value)` tuples, none of them equal to a str.
        Value::Model(_) => Ok(false),
        Value::None | Value::Bool(_) | Value::Int(_) | Value::Float(_) | Value::Exception(_) => {
            Err(raised(
                "TypeError",
                format!(
                    "argument of type '{}' is not iterable",
                    container.type_name()
                ),
            ))
        }
        Value::Str(_) | Value::Enum(_) | Value::Ext(_) => Err(unported(format!(
            "'in' on a {} object",
            container.type_name()
        ))),
    }
}

/// `container[name]` of Python for a str `name` that `name in container` found.
///
/// # Errors
///
/// The `TypeError` of a container that takes no str index.
fn item_str(container: &Value, name: &str) -> Result<Value, Error> {
    if container.as_str_like().is_some() {
        return Err(raised(
            "TypeError",
            "string indices must be integers, not 'str'",
        ));
    }
    match container {
        Value::Dict(dict) => dict
            .get(&Value::from(name))
            .cloned()
            .ok_or_else(|| raised("KeyError", pystr::repr(name))),
        Value::List(_) | Value::Tuple(_) => Err(raised(
            "TypeError",
            format!(
                "{} indices must be integers or slices, not str",
                container.type_name()
            ),
        )),
        Value::Set(_) | Value::FrozenSet(_) => Err(raised(
            "TypeError",
            format!("'{}' object is not subscriptable", container.type_name()),
        )),
        _ => Err(unported(format!(
            "subscript of a {} object",
            container.type_name()
        ))),
    }
}

/// `json.loads(text)` as `former_planning_values` calls it.
// WAITING (eos-coremodel): `pyjson::loads` refuses a lone surrogate escape and stops at
// 500 nested containers, where Python's `json` reads both (case
// `optimization/validate_json_limits`, skipped).
fn json_loads(text: &str) -> Result<Value, Error> {
    eos_coremodel::pyjson::loads(text).map_err(|error| raised(error.class, error.message))
}

/// `former_planning_values(section, former)`: the values of `FORMER_PLANNING_FIELDS` in
/// `former`, without `horizon_hours` for `genetic0`, penalties given as text decoded as
/// JSON.
///
/// # Errors
///
/// The `TypeError` of a `former` that is no dict (a str or list that holds a name of
/// `FORMER_PLANNING_FIELDS`, a number), the `JSONDecodeError` of penalties that are no JSON.
pub fn former_planning_values(section: &str, former: &Value) -> Result<Dict, Error> {
    let mut values = Dict::new();
    for name in FORMER_PLANNING_FIELDS {
        if contains_str(former, name)? {
            values.insert(Value::from(name), item_str(former, name)?);
        }
    }
    if section == "genetic0" {
        values.remove(&Value::from("horizon_hours"));
    }
    let penalties = Value::from("penalties");
    let text = values
        .get(&penalties)
        .and_then(Value::as_str_like)
        .map(str::to_owned);
    if let Some(text) = text {
        values.insert(penalties, json_loads(&text)?);
    }
    Ok(values)
}

/// `float(value)` of Python.
///
/// # Errors
///
/// The `ValueError` of a str or bytes that is no number, the `OverflowError` of an int
/// beyond the floats, the `TypeError` of another type, the typed error `Unported` for
/// objects of an extension type.
fn py_float(value: &Value) -> Result<f64, Error> {
    let not_a_number = || {
        raised(
            "TypeError",
            format!(
                "float() argument must be a string or a real number, not '{}'",
                value.type_name()
            ),
        )
    };
    if let Some(text) = value.as_str_like() {
        return pystr::float(text).map_err(|_| {
            // The message shows `repr` of the object: of a str enum member its own repr.
            raised(
                "ValueError",
                format!("could not convert string to float: {}", value.repr()),
            )
        });
    }
    match value {
        Value::Bool(flag) => Ok(if *flag { 1.0 } else { 0.0 }),
        Value::Int(int) => int_to_f64(int),
        Value::Float(number) => Ok(*number),
        Value::Enum(member) if member.class.kind.is_int() => match member.value() {
            Value::Int(int) => int_to_f64(int),
            _ => Err(not_a_number()),
        },
        Value::Bytes(bytes) => float_of_bytes(bytes),
        Value::Ext(_) => Err(unported(format!(
            "float() of a {} object",
            value.type_name()
        ))),
        _ => Err(not_a_number()),
    }
}

/// `float(bytes)`: `PyFloat_FromString` on the bytes, which knows ASCII only: C-locale
/// white space around the number, single underscores between digits, `inf`, `infinity`
/// and `nan` in any case with a sign; a NUL or a byte beyond ASCII is junk. The parse is
/// the one of a str (`pystr::float`) on the bytes with each byte beyond ASCII replaced by
/// `?` (junk to both parsers: a str would read the decimal digits and white space of
/// Unicode in UTF-8); the message shows the `repr` of all bytes.
fn float_of_bytes(bytes: &[u8]) -> Result<f64, Error> {
    let text: String = bytes
        .iter()
        .map(|&b| if b.is_ascii() { char::from(b) } else { '?' })
        .collect();
    pystr::float(&text).map_err(|_| {
        raised(
            "ValueError",
            format!("could not convert string to float: {}", bytes_repr(bytes)),
        )
    })
}

/// `float(int)`.
fn int_to_f64(int: &Int) -> Result<f64, Error> {
    int.to_f64()
        .ok_or_else(|| raised("OverflowError", "int too large to convert to float"))
}

/// `dict.setdefault(key, value)`.
fn setdefault(data: &mut Dict, key: &str, value: Value) {
    let key = Value::from(key);
    if data.get(&key).is_none() {
        data.insert(key, value);
    }
}

/// `dict.pop(key, None)`.
fn pop(data: &mut Dict, key: &str) -> Value {
    data.remove(&Value::from(key)).unwrap_or(Value::None)
}

/// `normalize_optimization_settings(value, migration)`: moves the settings of former
/// releases to their keys of now. A value that is no dict is returned unchanged.
///
/// Each former search setting is checked and warned about
/// ([`ignore_former_search_setting`]); `algorithm`, `genetic` and `genetic0` are dropped.
/// The planning values of `genetic0` (with `algorithm` `GENETIC0`) or else of `genetic` are
/// defaults of the keys of now, as are `interval`, `hours` and `penalty` of releases before.
/// With `migration`, `GENETIC0` sets the interval of 1 h and its measurement age; a
/// configuration of the classic optimizer (no algorithm, no former section, `hours` or
/// `penalty`) sets the interval of 1 h, no tail and the terminal value mode `FIXED`.
///
/// # Errors
///
/// The `ValidationError` of a former search setting, the exceptions of
/// [`former_planning_values`] and of `float(penalty)`.
pub fn normalize_optimization_settings(value: &Value, migration: bool) -> Result<Value, Error> {
    let Value::Dict(original) = value else {
        return Ok(value.clone());
    };
    let mut data = original.clone();
    for (path, _) in former_search_settings() {
        // `former = data.get(parent) if parent else data`, used where it is a dict.
        let setting = match path.split_once('/') {
            Some((parent, name)) => match data.get(&Value::from(parent)) {
                Some(Value::Dict(section)) => section.get(&Value::from(name)).cloned(),
                _ => None,
            },
            None => data.get(&Value::from(path)).cloned(),
        };
        if let Some(setting) = setting {
            ignore_former_search_setting(path, &setting)?;
        }
    }
    let algorithm = pop(&mut data, "algorithm");
    let or_empty = |value: Value| -> Result<Value, Error> {
        Ok(if truthy(&value)? {
            value
        } else {
            Value::Dict(Dict::new())
        })
    };
    let genetic = or_empty(pop(&mut data, "genetic"))?;
    let genetic0 = or_empty(pop(&mut data, "genetic0"))?;
    let is_genetic0 = try_py_eq(&algorithm, &Value::from("GENETIC0")).map_err(Error::Raised)?;
    let classic = !is_genetic0
        && matches!(algorithm, Value::None)
        && !truthy(&genetic)?
        && !truthy(&genetic0)?
        && (data.get(&Value::from("hours")).is_some()
            || data.get(&Value::from("penalty")).is_some());
    let (section, legacy) = if is_genetic0 {
        ("genetic0", &genetic0)
    } else {
        ("genetic", &genetic)
    };
    for (key, former_value) in former_planning_values(section, legacy)?.into_pairs() {
        if data.get(&key).is_none() {
            data.insert(key, former_value);
        }
    }
    if data.get(&Value::from("interval")).is_some() {
        let interval = pop(&mut data, "interval");
        setdefault(&mut data, "interval_sec", interval);
    }
    if data.get(&Value::from("hours")).is_some() {
        let hours = pop(&mut data, "hours");
        setdefault(&mut data, "horizon_hours", hours);
    }
    if data.get(&Value::from("penalty")).is_some() {
        let penalty = py_float(&pop(&mut data, "penalty"))?;
        let penalties =
            Dict::from_str_pairs(vec![("ev_soc_miss".to_owned(), Value::Float(penalty))]);
        setdefault(&mut data, "penalties", Value::Dict(penalties));
    }
    if is_genetic0 && migration {
        setdefault(&mut data, "interval_sec", Value::from(3600));
        setdefault(
            &mut data,
            "measurement_max_age_seconds",
            Value::from(GENETIC0_MEASUREMENT_MAX_AGE_SECONDS),
        );
    }
    if classic {
        setdefault(&mut data, "interval_sec", Value::from(3600));
        setdefault(&mut data, "tail_horizon_hours", Value::from(0));
        setdefault(&mut data, "terminal_value_mode", Value::from("FIXED"));
    }
    Ok(Value::Dict(data))
}

/// `client_optimization_settings(optimization)`: the settings of a client without the
/// defaults of GENETIC0 (`normalize_optimization_settings(..., migration=False)`).
///
/// # Errors
///
/// Those of [`normalize_optimization_settings`].
pub fn client_optimization_settings(optimization: &Value) -> Result<Value, Error> {
    normalize_optimization_settings(optimization, false)
}

/// What the model validator `normalize_legacy_settings` raises, as pydantic-core converts
/// it: a `ValidationError` gives its line errors, the others as
/// [`crate::raised_in_validator`].
fn validator_error(error: Error) -> FnError {
    match error {
        Error::Validation(error) => FnError::Validation(error.errors),
        Error::Raised(error) => crate::raised_in_validator(error),
    }
}

/// The computed field `horizon`: `int(float(horizon_hours * 3600) / interval_sec)`, 0 for
/// an interval of `None` or 0 and hours of `None`.
fn horizon(model: &ModelInstance) -> Result<Value, PyErrorValue> {
    let interval = model.getattr("interval_sec")?;
    if matches!(interval, Value::None) || try_py_eq(interval, &Value::from(0))? {
        return Ok(Value::from(0));
    }
    let hours = model.getattr("horizon_hours")?;
    if matches!(hours, Value::None) {
        return Ok(Value::from(0));
    }
    let as_error = |error: Error| match error {
        Error::Raised(error) => error,
        Error::Validation(error) => PyErrorValue {
            class: "ValidationError".to_owned(),
            message: error.to_string(),
        },
    };
    let (Value::Int(hours), Value::Int(interval)) = (hours, interval) else {
        return Err(PyErrorValue {
            class: "Unported".to_owned(),
            message: format!(
                "horizon of horizon_hours {} and interval_sec {}",
                hours.repr(),
                interval.repr()
            ),
        });
    };
    let seconds = Int::from_big(hours.to_big() * BigInt::from(3600));
    let steps = int_to_f64(&seconds).map_err(as_error)? / int_to_f64(interval).map_err(as_error)?;
    if steps.is_nan() {
        return Err(PyErrorValue {
            class: "ValueError".to_owned(),
            message: "cannot convert float NaN to integer".to_owned(),
        });
    }
    if steps.is_infinite() {
        return Err(PyErrorValue {
            class: "OverflowError".to_owned(),
            message: "cannot convert float infinity to integer".to_owned(),
        });
    }
    Ok(Value::Int(int_of_whole_float(steps.trunc())))
}

/// The computed field `keys`: the sorted distinct columns of the solution of the EMS, none
/// in documentation mode, without an EMS or without a solution.
fn solution_keys() -> Result<Value, PyErrorValue> {
    let runtime = runtime::current();
    if runtime.documentation_mode {
        return Ok(Value::List(Vec::new()));
    }
    let Some(ems) = &runtime.ems else {
        return Ok(Value::List(Vec::new()));
    };
    let columns = ems.optimization_solution_columns()?.unwrap_or_default();
    let keys: BTreeSet<String> = columns.into_iter().collect();
    Ok(Value::List(keys.into_iter().map(Value::from).collect()))
}

/// `_unknown_penalties`: the names whose warning was logged, in this process.
static UNKNOWN_PENALTIES: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

/// `_unknown_penalties.clear()`: every unknown name is logged again.
pub fn clear_unknown_penalties() {
    UNKNOWN_PENALTIES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}

/// `OptimizationCommonSettings.validate_penalties` (after): finite prices of at least 0, a
/// number given as text converted; a name the optimizer does not know stays without effect
/// and is logged once.
fn validate_penalties(value: &Value) -> Result<Value, FnError> {
    let (Value::Dict(penalties), Value::Dict(known)) = (value, default_penalties()) else {
        return Ok(value.clone());
    };
    let mut prices = Dict::new();
    for (key, price) in penalties.iter() {
        let name = key.str();
        if known.get(key).is_none() {
            let new = UNKNOWN_PENALTIES
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(name.clone());
            if new {
                let names: Vec<String> = known.iter().map(|(name, _)| name.str()).collect();
                runtime::log(
                    "WARNING",
                    &format!(
                        "optimization.penalties: '{name}' is unknown and has no effect. Known \
                         are: {}.",
                        names.join(", ")
                    ),
                );
            }
            prices.insert(key.clone(), price.clone());
            continue;
        }
        let number = py_float(price).map_err(|_| {
            FnError::Value(format!(
                "penalties.{name} must be a finite number, got {}.",
                price.repr()
            ))
        })?;
        if !number.is_finite() || number < 0.0 {
            return Err(FnError::Value(format!(
                "penalties.{name} must be finite and at least 0, got {}.",
                price.repr()
            )));
        }
        let price = match price {
            Value::Str(_) => Value::Float(number),
            other => other.clone(),
        };
        prices.insert(key.clone(), price);
    }
    Ok(Value::Dict(prices))
}

/// `DEFAULT_PENALTIES`: the default of `penalties`.
fn default_penalties() -> Value {
    Value::Dict(Dict::from_str_pairs(vec![
        ("ev_soc_miss".to_owned(), Value::from(10)),
        ("ac_charge_break_even".to_owned(), Value::Float(1.0)),
        ("battery_full_charge_miss".to_owned(), Value::from(10)),
        ("battery_reserve_miss".to_owned(), Value::from(10)),
    ]))
}

/// `SearchCommonSettings()`.
fn default_search() -> Result<Value, PyErrorValue> {
    model::model_validate(search_common_settings(), &Value::Dict(Dict::new()), None).map_err(
        |error| match error {
            Error::Raised(error) => error,
            Error::Validation(error) => PyErrorValue {
                class: "ValidationError".to_owned(),
                message: error.to_string(),
            },
        },
    )
}

/// `class OptimizationCommonSettings(SettingsBaseModel)`.
#[must_use]
pub fn optimization_common_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        settings_model(
            "OptimizationCommonSettings",
            MODULE,
            "Settings of the device-by-device optimizer.",
        )
        .model_validator(
            "normalize_legacy_settings",
            ModelValidatorFn::Before(Arc::new(|value, _| {
                normalize_optimization_settings(value, true).map_err(validator_error)
            })),
        )
        .field(
            "interval_sec",
            Type::Literal(vec![Value::from(900), Value::from(3600)]),
            Field::default(3600).json_schema_extra(extra(
                "The optimization interval [sec]. Defaults to 3600 seconds (1 hour)",
                Some(vec![Value::from(3600), Value::from(900)]),
            )),
        )
        .field(
            "horizon_hours",
            Type::Int,
            Field::default(24).ge(0).json_schema_extra(extra(
                "The general time window within which the energy optimization goal shall be \
                 achieved [h]. Defaults to 24 hours.",
                Some(vec![Value::from(24)]),
            )),
        )
        .field(
            "measurement_max_age_seconds",
            Type::Int,
            Field::default(900).gt(0).description(
                "Maximum age of SoC measurements used for configuration-based optimization \
                 [s]. Set it to more than twice ems.interval, so that the last SoC still \
                 counts if a single run cannot read a new one. Without an explicit SoC or \
                 usable measurement, the initial SoC defaults to 0%.",
            ),
        )
        .field(
            "tail_horizon_hours",
            Type::Int,
            Field::default(48).ge(0).json_schema_extra(extra(
                "Forecast lookahead after the control horizon [h]. No tail commands are \
                 issued. Set 0 to disable.",
                None,
            )),
        )
        .field(
            "terminal_value_mode",
            Type::Enum(Arc::clone(terminal_value_mode())),
            Field::default(terminal_value_mode().member("AUTO")).json_schema_extra(extra(
                "How to value the energy left in the battery at the end of the control \
                 horizon. AUTO solves the forecast tail with an AUTO continuation proxy at its \
                 end (or only the proxy if tail is zero); FIXED uses \
                 'terminal_value_euro_per_kwh'. Defaults to AUTO.",
                Some(vec![Value::from("AUTO"), Value::from("FIXED")]),
            )),
        )
        .field(
            "terminal_value_euro_per_kwh",
            Type::Float,
            Field::default(0.0).json_schema_extra(extra(
                "Value assigned to usable battery energy remaining at the end of the \
                 optimization horizon [EUR/kWh]. This terminal value is independent of the \
                 battery LCOS. Only used with terminal_value_mode = FIXED. Defaults to 0 \
                 EUR/kWh.",
                Some(vec![Value::Float(0.0), Value::Float(0.20)]),
            )),
        )
        .field(
            "terminal_value_window_hours",
            Type::Int,
            Field::default(24).ge(1).json_schema_extra(extra(
                "Length of the trailing window at the effective tail end the AUTO continuation \
                 curve is derived from [h]. One day covers a full load and PV cycle. Defaults \
                 to 24 hours.",
                Some(vec![Value::from(24)]),
            )),
        )
        .field(
            "penalties",
            Type::dict(
                Type::Str,
                Type::Union(vec![Type::Float, Type::Int, Type::Str]),
            ),
            Field::factory("OptimizationCommonSettings.<lambda>", default_penalties)
                .json_schema_extra(extra(
                    "Penalty parameters used in fitness evaluation.",
                    Some(vec![Value::Dict(Dict::from_str_pairs(vec![(
                        "ev_soc_miss".to_owned(),
                        Value::from(10),
                    )]))]),
                )),
        )
        .field(
            "search",
            Type::Model(Arc::clone(search_common_settings())),
            Field::try_factory("SearchCommonSettings", default_search).json_schema_extra(extra(
                "OHMRAKEL42 optimizer configuration.",
                Some(vec![Value::Dict(Dict::from_str_pairs(vec![
                    ("time_budget_seconds".to_owned(), Value::Float(30.0)),
                    ("effort".to_owned(), Value::from("NORMAL")),
                ]))]),
            )),
        )
        .field(
            "self_consumption_interpolator",
            Type::Enum(Arc::clone(grid_interpolator_backend())),
            Field::default(grid_interpolator_backend().member("SCIPY")).json_schema_extra(extra(
                "How the inverter's self-consumption probability table is evaluated \
                     [scipy | numpy]. 'scipy' (default) uses scipy.interpolate. 'numpy' gives \
                     the same values without importing SciPy, which saves about 35 MB RSS \
                     after the first optimization run (useful on devices with little RAM); a \
                     run takes about 2.5 % longer.",
                Some(vec![Value::from("scipy"), Value::from("numpy")]),
            )),
        )
        .field_validator(
            &["penalties"],
            "validate_penalties",
            FieldValidatorFn::After(Arc::new(|value, _| validate_penalties(value))),
        )
        .try_computed_field(
            "horizon",
            Type::Int,
            Some("Number of optimization steps."),
            horizon,
        )
        .try_computed_field(
            "keys",
            Type::list(Type::Str),
            Some("The keys of the solution."),
            |_| solution_keys(),
        )
        .build()
    })
}
