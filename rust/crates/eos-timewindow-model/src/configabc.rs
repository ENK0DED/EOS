//! The model classes of `akkudoktoreos.config.configabc` and the functions of their
//! validators and serializer.
//!
//! The classes are built for the weekday names of the process (`calendar.day_name`, which
//! `validate_day_of_week_with_locale` reads): [`models`] for the C locale, which the
//! reference has without `LC_TIME`, [`Models::new`] for the names of another locale.

use std::sync::{Arc, OnceLock};

use eos_coremodel::pydantic::pydantic_base_model;
use eos_numeric::PyException;
use eos_pydantic::errors::ErrorKind;
use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::schema::{
    Field, FieldValidatorFn, ModelBuilder, ModelClass, ModelValidatorFn, Type, TypeVar,
};
use eos_pydantic::validate::{FnError, Info};
use eos_pydantic::value::{Dict, EnumKind, Int, ModelInstance, PyErrorValue, Value};
use eos_pydantic_time as pt;
use eos_pydantic_time::objects::{as_duration, as_time, from_duration, from_time, tp_name};
use eos_time::datetime::{Time, TimeClass};
use eos_time::datetimeutil::Input;
use eos_time::duration::Duration;
use eos_time::error::Kind;
use eos_timewindow::Error;
use eos_timewindow::configabc::{C_DAY_NAMES, DayOfWeek, TimeWindow, zero_duration};

/// `__module__` of every class.
pub const MODULE: &str = "akkudoktoreos.config.configabc";

/// The names of the six classes, as `__name__` gives them.
pub const TIME_WINDOW: &str = "TimeWindow";
/// `ValueTimeWindow`.
pub const VALUE_TIME_WINDOW: &str = "ValueTimeWindow";
/// `TimeWindowSequence`, generic over `TimeWindowT`.
pub const TIME_WINDOW_SEQUENCE: &str = "TimeWindowSequence";
/// `TimeWindowSequence[ValueTimeWindow]`, the parametrized class pydantic creates.
pub const VALUE_WINDOWS_GENERIC: &str = "TimeWindowSequence[ValueTimeWindow]";
/// `ValueTimeWindowSequence`.
pub const VALUE_TIME_WINDOW_SEQUENCE: &str = "ValueTimeWindowSequence";
/// `CycleTimeWindowSequence`.
pub const CYCLE_TIME_WINDOW_SEQUENCE: &str = "CycleTimeWindowSequence";

/// `calendar.day_name` of a process, Monday first.
pub type DayNames = [String; 7];

/// The six classes, declared for one set of process weekday names.
#[derive(Clone)]
pub struct Models {
    /// `TimeWindow`.
    pub time_window: Arc<ModelClass>,
    /// `ValueTimeWindow(TimeWindow)`.
    pub value_time_window: Arc<ModelClass>,
    /// `TimeWindowSequence(SettingsBaseModel, Generic[TimeWindowT])`.
    pub time_window_sequence: Arc<ModelClass>,
    /// `TimeWindowSequence[ValueTimeWindow]`.
    pub value_windows_generic: Arc<ModelClass>,
    /// `ValueTimeWindowSequence(TimeWindowSequence[ValueTimeWindow])`.
    pub value_time_window_sequence: Arc<ModelClass>,
    /// `CycleTimeWindowSequence(ValueTimeWindowSequence)`.
    pub cycle_time_window_sequence: Arc<ModelClass>,
    /// The weekday names the classes were declared for.
    pub day_names: Arc<DayNames>,
}

/// The classes for the weekday names of the C locale (`calendar.day_name` without
/// `LC_TIME`).
pub fn models() -> &'static Models {
    static MODELS: OnceLock<Models> = OnceLock::new();
    MODELS.get_or_init(|| Models::new(C_DAY_NAMES.map(str::to_owned)))
}

impl Models {
    /// The classes for a process whose `calendar.day_name` is `day_names`.
    pub fn new(day_names: DayNames) -> Self {
        let day_names = Arc::new(day_names);
        let time_window = window_fields(settings_base_model(TIME_WINDOW), &day_names).build();
        let value_time_window = window_fields(
            settings_base_model(VALUE_TIME_WINDOW).subclass_of(&time_window),
            &day_names,
        )
        .field(
            "value",
            Type::optional(Type::Float),
            Field::default(Value::None).ge(0).json_schema_extra(extra(
                "Value applicable during this time window.",
                vec![Value::Float(0.288)],
            )),
        )
        .build();
        let time_window_sequence = settings_base_model(TIME_WINDOW_SEQUENCE)
            .field(
                "windows",
                Type::list(TypeVar::bound(
                    "TimeWindowT",
                    Type::Model(Arc::clone(&time_window)),
                )),
                windows_field("List of TimeWindow objects that make up this sequence."),
            )
            .build();
        let value_windows_generic = settings_base_model(VALUE_WINDOWS_GENERIC)
            .generic_of(&time_window_sequence)
            .field(
                "windows",
                Type::list(Type::Model(Arc::clone(&value_time_window))),
                windows_field("List of TimeWindow objects that make up this sequence."),
            )
            .build();
        let value_windows = |builder: ModelBuilder| {
            builder.field(
                "windows",
                Type::list(Type::Model(Arc::clone(&value_time_window))),
                windows_field(
                    "Ordered list of value time windows. Each window defines a time interval \
                     and an associated value.",
                ),
            )
        };
        let value_time_window_sequence = value_windows(
            settings_base_model(VALUE_TIME_WINDOW_SEQUENCE).subclass_of(&value_windows_generic),
        )
        .build();
        let cycle_time_window_sequence = value_windows(
            settings_base_model(CYCLE_TIME_WINDOW_SEQUENCE)
                .subclass_of(&value_time_window_sequence),
        )
        .build();
        Self {
            time_window,
            value_time_window,
            time_window_sequence,
            value_windows_generic,
            value_time_window_sequence,
            cycle_time_window_sequence,
            day_names,
        }
    }

    /// The six classes, in the order of the module.
    pub fn all(&self) -> [&Arc<ModelClass>; 6] {
        [
            &self.time_window,
            &self.value_time_window,
            &self.time_window_sequence,
            &self.value_windows_generic,
            &self.value_time_window_sequence,
            &self.cycle_time_window_sequence,
        ]
    }

    /// The weekday names as `validate_day_of_week_with_locale` takes them.
    pub fn day_name_refs(&self) -> [&str; 7] {
        day_name_refs(&self.day_names)
    }
}

fn day_name_refs(names: &DayNames) -> [&str; 7] {
    [0, 1, 2, 3, 4, 5, 6].map(|i| names[i].as_str())
}

/// `class <name>(SettingsBaseModel)`: `PydanticBaseModel` with its config and `_uuid`.
// WAITING (eos-commonsettings): `SettingsBaseModel` is `PydanticBaseModel` with the class
// variable `config` (the `ConfigEOS` of `ConfigMixin`), which no time window reads.
pub fn settings_base_model(name: &str) -> ModelBuilder {
    pydantic_base_model(name).module(MODULE)
}

/// `json_schema_extra={"description": ..., "examples": [...]}`.
fn extra(description: &str, examples: Vec<Value>) -> Value {
    Value::Dict(Dict::from_str_pairs(vec![
        ("description".to_owned(), Value::from(description)),
        ("examples".to_owned(), Value::List(examples)),
    ]))
}

/// `windows: list[...] = Field(default_factory=list, json_schema_extra={"description": ...})`.
fn windows_field(description: &str) -> Field {
    Field::factory("list", || Value::List(Vec::new())).json_schema_extra(Value::Dict(
        Dict::from_str_pairs(vec![("description".to_owned(), Value::from(description))]),
    ))
}

/// The fields, validators and serializer of `TimeWindow`, which `ValueTimeWindow` inherits.
fn window_fields(builder: ModelBuilder, day_names: &Arc<DayNames>) -> ModelBuilder {
    let names = Arc::clone(day_names);
    builder
        .field(
            "start_time",
            pt::time(),
            Field::required().json_schema_extra(extra(
                "Naive start time of the time window (time of day, no timezone). Interpreted \
                 in the timezone of the datetime passed to contains() or earliest_start_time().",
                vec![Value::from("00:00:00")],
            )),
        )
        .field(
            "duration",
            pt::pendulum_duration(),
            Field::default(from_duration(zero_duration())).json_schema_extra(extra(
                "Duration of the time window starting from `start_time`.",
                vec![Value::from("2 hours")],
            )),
        )
        .field(
            "end_time",
            Type::optional(pt::time()),
            Field::default(Value::None).json_schema_extra(extra(
                "Optional exclusive end time of the window. The effective end is the later of \
                 end_time and start_time + duration. End time follows local wall-clock time \
                 across daylight saving time changes. If None (the default), the window ends \
                 at start_time + duration.",
                vec![Value::None, Value::from("12:00:00")],
            )),
        )
        .field(
            "day_of_week",
            Type::Union(vec![Type::Int, Type::Str, Type::None]),
            Field::default(Value::None).json_schema_extra(extra(
                "Optional day of the week on which the time window must start. Can be \
                 specified as integer (0=Monday to 6=Sunday) or localized weekday name. For \
                 overnight windows, the restriction applies to the start date.",
                vec![Value::None],
            )),
        )
        .field(
            "date",
            Type::optional(pt::pendulum_date()),
            Field::default(Value::None).json_schema_extra(extra(
                "Optional specific calendar date on which the time window must start. For \
                 overnight windows, this restriction applies to the start date, not the date \
                 of each datetime tested by contains().",
                vec![Value::None],
            )),
        )
        .field(
            "month",
            Type::optional(Type::Int),
            Field::default(Value::None)
                .ge(1)
                .le(12)
                .json_schema_extra(extra(
                    "Optional calendar month restriction (1=January to 12=December). The \
                     window's start date must fall in this month, including for overnight \
                     windows that extend into the following month.",
                    vec![Value::None, Value::from(10)],
                )),
        )
        .field(
            "locale",
            Type::optional(Type::Str),
            Field::default(Value::None).json_schema_extra(extra(
                "Locale used to parse weekday names in `day_of_week` when given as string. If \
                 not set, Pendulum's default locale is used. Examples: 'en', 'de', 'fr', etc.",
                vec![Value::None],
            )),
        )
        .field_validator(
            &["start_time", "end_time"],
            "require_naive_time",
            FieldValidatorFn::After(Arc::new(|value: &Value, _: &Info| {
                Ok(require_naive_time(value))
            })),
        )
        .field_validator(
            &["duration"],
            "transform_to_duration",
            FieldValidatorFn::Before(Arc::new(|value: &Value, _: &Info| {
                transform_to_duration(value)
                    .map(from_duration)
                    .map_err(|e| fn_error(&e))
            })),
        )
        .model_validator(
            "validate_day_of_week_with_locale",
            ModelValidatorFn::AfterInPlace(Arc::new(move |instance: &mut Value, _: &Info| {
                day_of_week_validator(instance, &day_name_refs(&names)).map_err(|e| match e {
                    DayError::Raised(e) => fn_error(&e),
                    DayError::Assign(ModelError::Validation(v)) => FnError::Validation(v.errors),
                    DayError::Assign(ModelError::Raised(p)) => FnError::Other(p),
                })
            })),
        )
        .try_field_serializer(&["duration"], "serialize_duration", |_, value| {
            serialize_duration(value)
        })
        .serializer_return_type(Type::Str)
}

// ---------------------------------------------------------------- errors

/// The exception object of an error of `eos-timewindow`.
pub fn exception(error: &Error) -> PyErrorValue {
    match error {
        Error::Py(e) => pt::value::exception(e),
        other => PyErrorValue {
            class: other.class_name().to_owned(),
            message: other.to_string(),
        },
    }
}

/// What pydantic makes of an exception a validator raises: a `value_error` for a
/// `ValueError`, any other exception goes out of the validation.
pub fn fn_error(error: &Error) -> FnError {
    match error {
        Error::Py(e) => pt::value::fn_error(e),
        other if other.is_value_error() => FnError::Known(Box::new(ErrorKind::new(
            "value_error",
            vec![("error", Value::Exception(exception(other)))],
        ))),
        other => FnError::Other(exception(other)),
    }
}

// ---------------------------------------------------------------- validators

/// `TimeWindow.require_naive_time(value)` on the `Time` the field schema returned (or the
/// `None` of `end_time`).
pub fn require_naive_time(value: &Value) -> Value {
    match as_time(value) {
        Some(time) => {
            TimeWindow::require_naive_time(Some(time.clone())).map_or(Value::None, from_time)
        }
        None => value.clone(),
    }
}

/// `TimeWindow.transform_to_duration(value)`: `to_duration(value)` of any value.
///
/// A value `eos-time` has no form for (bytes, sets, models) is an unsupported type, also as
/// an item of a list or tuple of four, where `pendulum.duration(days=..., hours=...,
/// minutes=..., seconds=...)` raises the `TypeError` of the first component it reads.
///
/// # Errors
///
/// The errors of `to_duration`.
pub fn transform_to_duration(value: &Value) -> eos_timewindow::Result<Duration> {
    match pt::value::to_input(value) {
        Some(input) => TimeWindow::transform_to_duration(&input),
        None => unconvertible_duration(value),
    }
}

fn type_error(message: String) -> Error {
    Error::new(Kind::TypeError, message)
}

fn unconvertible_duration(value: &Value) -> eos_timewindow::Result<Duration> {
    let items = match value {
        Value::List(items) | Value::Tuple(items) => items,
        other => {
            return Err(Error::value(format!(
                "Unsupported input type: {}",
                other.class_repr()
            )));
        }
    };
    if items.len() != 4 {
        return Err(Error::value(format!(
            "Expected tuple/list length 4, got {}",
            items.len()
        )));
    }
    // `Duration.__new__` computes `days + years * 365 + months * 30` first; then
    // `timedelta.__new__` checks the type of seconds, minutes and hours, in that order.
    for (index, component) in [
        (0, None),
        (3, Some("seconds")),
        (2, Some("minutes")),
        (1, Some("hours")),
    ] {
        let item = &items[index];
        let Some(input) = pt::value::to_input(item) else {
            return Err(type_error(match (component, item) {
                (None, Value::Bytes(_)) => "can't concat int to bytes".to_owned(),
                (None, item) => format!(
                    "unsupported operand type(s) for +: '{}' and 'int'",
                    item.type_name()
                ),
                (Some(name), item) => format!(
                    "unsupported type for timedelta {name} component: {}",
                    item.type_name()
                ),
            }));
        };
        // The `TypeError` of this component alone is the one it raises in its turn.
        let mut alone = vec![Input::Int(0); 4];
        alone[index] = input;
        if let Err(Error::Py(e)) = TimeWindow::transform_to_duration(&Input::List(alone))
            && e.kind == Kind::TypeError
        {
            return Err(Error::Py(e));
        }
    }
    Err(Error::new(
        Kind::NotImplementedError,
        "a duration item without a Python form",
    ))
}

/// What `validate_day_of_week_with_locale` raises: an exception of its own, or what the
/// validated assignment `self.day_of_week = i` raises.
enum DayError {
    Raised(Error),
    Assign(ModelError),
}

impl From<Error> for DayError {
    fn from(error: Error) -> Self {
        Self::Raised(error)
    }
}

/// `bool(value)` of the values a field of a window can hold.
fn truthy(value: &Value) -> bool {
    match value {
        Value::None => false,
        Value::Bool(b) => *b,
        Value::Int(Int::Small(i)) => *i != 0,
        Value::Float(f) => *f != 0.0,
        Value::Str(s) => !s.is_empty(),
        Value::Bytes(b) => !b.is_empty(),
        Value::List(items) | Value::Tuple(items) => !items.is_empty(),
        Value::Dict(dict) => !dict.is_empty(),
        Value::Set(items) | Value::FrozenSet(items) => !items.is_empty(),
        _ => true,
    }
}

/// A window of `eos-timewindow` holding only what the model validator reads.
fn day_window(day: DayOfWeek, locale: Option<String>) -> TimeWindow {
    TimeWindow {
        start_time: Time {
            hour: 0,
            minute: 0,
            second: 0,
            microsecond: 0,
            fold: 0,
            tz: None,
            class: TimeClass::Eos,
        },
        duration: zero_duration(),
        end_time: None,
        day_of_week: Some(day),
        date: None,
        month: None,
        locale,
    }
}

/// The int `isinstance(value, int)` sees, saturated: the validator only compares it with
/// 0 and 6.
fn as_int(value: &Value) -> Option<i64> {
    match value {
        Value::Bool(b) => Some(i64::from(*b)),
        Value::Int(Int::Small(i)) => Some(*i),
        Value::Int(Int::Big(big)) => Some(if big.sign() == num_bigint::Sign::Minus {
            i64::MIN
        } else {
            i64::MAX
        }),
        Value::Enum(member)
            if matches!(member.class.kind, EnumKind::IntMixin | EnumKind::IntEnum) =>
        {
            as_int(member.value())
        }
        _ => None,
    }
}

fn day_of_week_validator(instance: &mut Value, day_names: &[&str; 7]) -> Result<(), DayError> {
    let Value::Model(model) = &*instance else {
        return Ok(());
    };
    let day = model
        .getattr("day_of_week")
        .map_err(|e| DayError::Assign(ModelError::Raised(e)))?
        .clone();
    if matches!(day, Value::None) {
        return Ok(());
    }
    if let Some(i) = as_int(&day) {
        day_window(DayOfWeek::Int(i), None).validate_day_of_week_with_locale(day_names)?;
        return Ok(());
    }
    let name = match &day {
        Value::Str(name) => name.clone(),
        Value::Enum(member)
            if matches!(member.class.kind, EnumKind::StrEnum | EnumKind::StrMixin) =>
        {
            match member.value() {
                Value::Str(name) => name.clone(),
                _ => return Err(invalid_type(&day).into()),
            }
        }
        other => return Err(invalid_type(other).into()),
    };
    let locale = model
        .getattr("locale")
        .map_err(|e| DayError::Assign(ModelError::Raised(e)))?
        .clone();
    let mut window = match &locale {
        Value::Str(locale) => day_window(DayOfWeek::Str(name.clone()), Some(locale.clone())),
        _ => day_window(DayOfWeek::Str(name.clone()), None),
    };
    if let Err(error) = window.validate_day_of_week_with_locale(day_names) {
        // The names of the process missed; a locale that is no str goes to Babel when it is
        // true and is written by `str()` when it is false.
        return Err(match &locale {
            Value::Str(_) | Value::None => error.into(),
            other if truthy(other) => {
                type_error(format!("Unexpected value for identifier: {}", other.repr())).into()
            }
            other => Error::value(format!(
                "Invalid weekday name '{name}' for locale '{}'. Expected English names \
                 (monday\u{2013}sunday) or localized names.",
                other.str()
            ))
            .into(),
        });
    }
    let Some(DayOfWeek::Int(index)) = window.day_of_week else {
        return Ok(());
    };
    model::setattr(instance, "day_of_week", Value::from(index)).map_err(DayError::Assign)
}

fn invalid_type(value: &Value) -> Error {
    Error::value(format!(
        "Invalid type for day_of_week: {}",
        value.class_repr()
    ))
}

/// `window.validate_day_of_week_with_locale()` called on an instance (one of
/// `model_construct` or after an assignment): the instance after it, or what it raised.
///
/// # Errors
///
/// `ValueError`, `TypeError` and `UnknownLocaleError` of the validator, the
/// `AttributeError` of a field the instance lacks, and the `ValidationError` of the
/// assignment it makes.
pub fn validate_day_of_week_with_locale(
    instance: &mut Value,
    day_names: &[&str; 7],
) -> Result<(), ModelError> {
    day_of_week_validator(instance, day_names).map_err(|e| match e {
        DayError::Raised(e) => ModelError::Raised(exception(&e)),
        DayError::Assign(e) => e,
    })
}

// ---------------------------------------------------------------- serializer

/// `serialize_duration(value)`: `"PT0S"` if `value.total_seconds() == 0` else
/// `str(value)`, for any value `model_construct` or `model_copy(update=...)` put there.
///
/// # Errors
///
/// The `AttributeError` of a value without `total_seconds`, and the errors of `str()`.
pub fn serialize_duration(value: &Value) -> Result<Value, PyErrorValue> {
    match as_duration(value) {
        Some(duration) => TimeWindow::serialize_duration(duration)
            .map(Value::Str)
            .map_err(|e| exception(&e)),
        None => Err(no_attribute(value, "total_seconds")),
    }
}

/// `AttributeError: '<type>' object has no attribute '<name>'`.
pub fn no_attribute(value: &Value, name: &str) -> PyErrorValue {
    let type_name = match value {
        Value::Ext(ext) => tp_name(ext.0.as_ref()),
        other => other.type_name(),
    };
    PyErrorValue {
        class: "AttributeError".into(),
        message: format!("'{type_name}' object has no attribute '{name}'"),
    }
}

/// The instance a model value holds.
pub fn instance(value: &Value) -> Option<&ModelInstance> {
    match value {
        Value::Model(model) => Some(model),
        _ => None,
    }
}
