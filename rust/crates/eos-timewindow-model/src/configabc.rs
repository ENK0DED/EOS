//! The model classes of `akkudoktoreos.config.configabc` and the functions of their
//! validators and serializer.
//!
//! The classes are built for the weekday names of the process (`calendar.day_name`, which
//! `validate_day_of_week_with_locale` reads): [`models`] for the C locale, which the
//! reference has without `LC_TIME`, [`Models::new`] for the names of another locale.

use std::cmp::Ordering;
use std::sync::{Arc, OnceLock};

use eos_coremodel::pydantic::pydantic_base_model;
use eos_numeric::{NdArray, PyException, py};
use eos_pydantic::errors::ErrorKind;
use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::schema::{
    Field, FieldValidatorFn, ModelBuilder, ModelClass, ModelValidatorFn, Type, TypeVar,
};
use eos_pydantic::validate::{FnError, Info};
use eos_pydantic::value::{Dict, EnumKind, Int, ModelInstance, PyErrorValue, Value};
use eos_pydantic_time as pt;
use eos_pydantic_time::objects::{as_duration, as_time, from_duration, from_time, tp_name};
use eos_time::datetime::{DateTime, DtClass, Time, TimeClass, Units};
use eos_time::datetimeutil::Input;
use eos_time::duration::Duration;
use eos_time::error::Kind;
use eos_time::timedelta::Num;
use eos_time::tz::TzArg;
use eos_timewindow::Error;
use eos_timewindow::configabc::{
    AsWindow, C_DAY_NAMES, Cycle, CycleTimeWindowSequence, DayOfWeek, TimeWindow,
    TimeWindowSequence, ValueTimeWindow, ValueTimeWindowSequence, context_grid, zero_duration,
};

/// `__module__` of every class.
pub const MODULE: &str = "akkudoktoreos.config.configabc";

/// The names of the seven classes, as `__name__` gives them.
pub const TIME_WINDOW: &str = "TimeWindow";
/// `ValueTimeWindow`.
pub const VALUE_TIME_WINDOW: &str = "ValueTimeWindow";
/// `TimeWindowSequence`, generic over `TimeWindowT`.
pub const TIME_WINDOW_SEQUENCE: &str = "TimeWindowSequence";
/// `TimeWindowSequence[TimeWindow]`, the parametrized class pydantic creates (the one
/// `tests/test_configabc.py` uses).
pub const WINDOWS_GENERIC: &str = "TimeWindowSequence[TimeWindow]";
/// `TimeWindowSequence[ValueTimeWindow]`, the parametrized class pydantic creates.
pub const VALUE_WINDOWS_GENERIC: &str = "TimeWindowSequence[ValueTimeWindow]";
/// `ValueTimeWindowSequence`.
pub const VALUE_TIME_WINDOW_SEQUENCE: &str = "ValueTimeWindowSequence";
/// `CycleTimeWindowSequence`.
pub const CYCLE_TIME_WINDOW_SEQUENCE: &str = "CycleTimeWindowSequence";

/// `calendar.day_name` of a process, Monday first.
pub type DayNames = [String; 7];

/// The seven classes, declared for one set of process weekday names.
#[derive(Clone)]
pub struct Models {
    /// `TimeWindow`.
    pub time_window: Arc<ModelClass>,
    /// `ValueTimeWindow(TimeWindow)`.
    pub value_time_window: Arc<ModelClass>,
    /// `TimeWindowSequence(SettingsBaseModel, Generic[TimeWindowT])`.
    pub time_window_sequence: Arc<ModelClass>,
    /// `TimeWindowSequence[TimeWindow]`.
    pub windows_generic: Arc<ModelClass>,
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
        let windows_generic = settings_base_model(WINDOWS_GENERIC)
            .generic_of(&time_window_sequence)
            .field(
                "windows",
                Type::list(Type::Model(Arc::clone(&time_window))),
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
            windows_generic,
            value_windows_generic,
            value_time_window_sequence,
            cycle_time_window_sequence,
            day_names,
        }
    }

    /// The seven classes, in the order of the module (the parametrized ones after
    /// `TimeWindowSequence`).
    pub fn all(&self) -> [&Arc<ModelClass>; 7] {
        [
            &self.time_window,
            &self.value_time_window,
            &self.time_window_sequence,
            &self.windows_generic,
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
pub fn settings_base_model(name: &str) -> ModelBuilder {
    pydantic_base_model(name)
        .subclass_of(eos_commonsettings::configabc::settings_base_model())
        .module(MODULE)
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
                require_naive_time(value).map_err(FnError::Other)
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

/// `TimeWindow.require_naive_time(value)`: `None` as it is, an aware time or date-time
/// with `replace(tzinfo=None)` (its fold and class kept), a naive one as it is. The field
/// validator only hands it the `Time` of the field schema or the `None` of `end_time`.
///
/// # Errors
///
/// The `AttributeError` of `value.tzinfo` for a value of any other type.
pub fn require_naive_time(value: &Value) -> Result<Value, PyErrorValue> {
    if matches!(value, Value::None) {
        return Ok(Value::None);
    }
    if let Some(time) = as_time(value) {
        return Ok(
            TimeWindow::require_naive_time(Some(time.clone())).map_or(Value::None, from_time)
        );
    }
    if let Some(dt) = pt::objects::as_datetime(value) {
        return Ok(match dt.tz {
            Some(_) => pt::objects::from_datetime(DateTime {
                tz: None,
                ..dt.clone()
            }),
            None => value.clone(),
        });
    }
    Err(match value {
        Value::Model(model) => match model.getattr("tzinfo") {
            Err(error) => error,
            Ok(_) => no_attribute(value, "tzinfo"),
        },
        other => no_attribute(other, "tzinfo"),
    })
}

/// `TimeWindow.transform_to_duration(value)`: `to_duration(value)` of any value.
///
/// A list or tuple has its length checked first and then each of its four components
/// converted on its own, as `to_duration` reads them: no container is walked, so a value
/// nested deeply is no deeper a call than a flat one. A component that is a container, or a
/// value `eos-time` has no form for (bytes, sets, models), is an unsupported type, where
/// `pendulum.duration(days=..., hours=..., minutes=..., seconds=...)` raises the
/// `TypeError` of the first component it reads.
///
/// # Errors
///
/// The errors of `to_duration`.
pub fn transform_to_duration(value: &Value) -> eos_timewindow::Result<Duration> {
    match value {
        Value::List(items) | Value::Tuple(items) => components_duration(value, items),
        // `to_duration` has no branch for a dict: what it holds is never read.
        Value::Dict(_) => Err(unsupported_input(value)),
        other => match pt::value::to_input(other) {
            Some(input) => TimeWindow::transform_to_duration(&input),
            None => Err(unsupported_input(other)),
        },
    }
}

fn type_error(message: String) -> Error {
    Error::new(Kind::TypeError, message)
}

/// `ValueError("Unsupported input type: <class '...'>")` of `to_duration`.
fn unsupported_input(value: &Value) -> Error {
    Error::value(format!("Unsupported input type: {}", value.class_repr()))
}

/// The `eos-time` input of a component of a duration list: `None` for a container, whose
/// items `to_duration` never reads, and for a value without a form.
fn component_input(value: &Value) -> Option<Input> {
    match value {
        Value::List(_) | Value::Tuple(_) | Value::Dict(_) => None,
        other => pt::value::to_input(other),
    }
}

/// `to_duration` of a list or tuple `value` with the items `items`.
fn components_duration(value: &Value, items: &[Value]) -> eos_timewindow::Result<Duration> {
    if items.len() != 4 {
        return Err(Error::value(format!(
            "Expected tuple/list length 4, got {}",
            items.len()
        )));
    }
    let inputs: Vec<Option<Input>> = items.iter().map(component_input).collect();
    // `Duration.__new__` computes `days + years * 365 + months * 30` first (`years` and
    // `months` are 0); then `timedelta.__new__` reads seconds, minutes, hours and days in
    // that order, each a `TypeError` for a type it does not take and an `OverflowError`
    // or `ValueError` for an infinite or NaN float; the range of the sum is checked only
    // after every component is read.
    for (index, step) in [
        (0, None),
        (3, Some("seconds")),
        (2, Some("minutes")),
        (1, Some("hours")),
        (0, Some("days")),
    ] {
        let item = &items[index];
        let Some(input) = &inputs[index] else {
            return Err(type_error(match (step, item) {
                (None, Value::Bytes(_)) => "can't concat int to bytes".to_owned(),
                (None, Value::List(_)) => {
                    "can only concatenate list (not \"int\") to list".to_owned()
                }
                (None, Value::Tuple(_)) => {
                    "can only concatenate tuple (not \"int\") to tuple".to_owned()
                }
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
        // What this component raises alone, if it raises it in its own step: the `+` of
        // days raises only a `TypeError`, the reading of a component a `TypeError` (of
        // seconds, minutes or hours: days is a number once its `+` passed) or the error
        // of making an int of a float.
        let mut alone = vec![Input::Int(0); 4];
        alone[index] = input.clone();
        if let Err(Error::Py(e)) = TimeWindow::transform_to_duration(&Input::List(alone)) {
            let own = match step {
                None => e.kind == Kind::TypeError,
                Some(_) => {
                    (e.kind == Kind::TypeError && index != 0)
                        || e.message.starts_with("cannot convert float")
                }
            };
            if own {
                return Err(Error::Py(e));
            }
        }
    }
    let all = inputs
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| {
            Error::new(
                Kind::NotImplementedError,
                "a duration item without a Python form",
            )
        })?;
    TimeWindow::transform_to_duration(&match value {
        Value::Tuple(_) => Input::Tuple(all),
        _ => Input::List(all),
    })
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

/// `bool(value)`: `__bool__`, else `__len__`, else true. A `timedelta` (also pendulum's
/// `Duration`) is false at zero, a model deriving `TimeWindowSequence` has the `__len__`
/// `len(self.windows)`, an enum member with a mixed-in type takes its value's truth.
///
/// # Errors
///
/// What `len(self.windows)` raises: the `AttributeError` of a missing `windows`, the
/// `TypeError` of one without a length.
fn truthy(value: &Value) -> Result<bool, PyErrorValue> {
    Ok(match value {
        Value::None => false,
        Value::Bool(b) => *b,
        Value::Int(Int::Small(i)) => *i != 0,
        Value::Float(f) => *f != 0.0,
        Value::Str(s) => !s.is_empty(),
        Value::Bytes(b) => !b.is_empty(),
        Value::List(items) | Value::Tuple(items) => !items.is_empty(),
        Value::Dict(dict) => !dict.is_empty(),
        Value::Set(items) | Value::FrozenSet(items) => !items.is_empty(),
        Value::Enum(member) if !matches!(member.class.kind, EnumKind::Plain) => {
            truthy(member.value())?
        }
        Value::Model(model) if derives_from(&model.class, "TimeWindowSequence") => {
            match model.getattr("windows")? {
                Value::List(items) | Value::Tuple(items) => !items.is_empty(),
                Value::Str(s) => !s.is_empty(),
                Value::Bytes(b) => !b.is_empty(),
                Value::Dict(dict) => !dict.is_empty(),
                Value::Set(items) | Value::FrozenSet(items) => !items.is_empty(),
                other => {
                    return Err(exception(&type_error(format!(
                        "object of type '{}' has no len()",
                        other.type_name()
                    ))));
                }
            }
        }
        other => as_duration(other).is_none_or(|d| d.td.total_microseconds() != 0),
    })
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
            other if truthy(other).map_err(|e| DayError::Assign(ModelError::Raised(e)))? => {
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

// ---------------------------------------------------------------- methods

/// The fields of a window instance as its methods read them.
///
/// A validated instance holds what the plain window of `eos-timewindow` holds, and the
/// methods are those of [`TimeWindow`]. An instance of `model_construct`, of an assignment
/// that failed halfway or of `model_copy(update=...)` can hold other values: those that
/// behave alike in the methods are converted (a date-time as `start_time` gives its
/// clock, a float weekday or month equal to an int is that int, a weekday or month that
/// equals no int never matches), the others are foreign. A foreign field is read where
/// Python reads it, and raises there what Python raises.
#[derive(Clone, Debug)]
pub struct WindowFields {
    /// The fields, with `00:00`, `Duration(0)` and `None` in place of foreign values.
    pub plain: TimeWindow,
    /// What reading `start_time.hour` raises, for a foreign `start_time` (or the
    /// `AttributeError` of a missing one).
    pub start_time: Option<PyErrorValue>,
    /// What reading `end_time.hour` raises, for a foreign `end_time`.
    pub end_time: Option<PyErrorValue>,
    /// A foreign `duration`.
    pub duration: Option<Value>,
    /// `date` holds a value no `Date` equals (a str, a date-time).
    pub never_date: bool,
    /// Whether `plain` holds every field as the instance holds it (a weekday, month and
    /// locale of the plain types): what a conversion to the plain types needs, where a
    /// method only needs the same answers (`5.0` and `True` equal ints, a foreign weekday
    /// equals none).
    pub exact: bool,
}

/// A weekday or a month that equals no int: it never matches.
const NEVER: i64 = i64::MIN;

/// The int a value equals, if any (`5.0 == 5`, `True == 1`), [`NEVER`] for one equal to
/// no int of `i64` (a bigger int, `5.5`, a str, a list).
fn equal_int(value: &Value) -> i64 {
    match value {
        Value::Bool(b) => i64::from(*b),
        Value::Int(Int::Small(i)) => *i,
        Value::Float(f) if f.fract() == 0.0 && f.abs() < 9.0e18 => *f as i64,
        Value::Enum(member)
            if matches!(member.class.kind, EnumKind::IntMixin | EnumKind::IntEnum) =>
        {
            equal_int(member.value())
        }
        _ => NEVER,
    }
}

/// `start_time` or `end_time`: the clock a method reads (`.hour`, `.minute`, `.second`,
/// `.microsecond`), or what reading `.hour` raises.
fn clock_of(value: &Value) -> Result<Time, PyErrorValue> {
    if let Some(time) = as_time(value) {
        return Ok(time.clone());
    }
    if let Some(dt) = pt::objects::as_datetime(value) {
        return Ok(Time {
            hour: dt.n.hour,
            minute: dt.n.minute,
            second: dt.n.second,
            microsecond: dt.n.microsecond,
            fold: 0,
            tz: None,
            class: TimeClass::Eos,
        });
    }
    Err(no_attribute(value, "hour"))
}

fn midnight() -> Time {
    Time {
        hour: 0,
        minute: 0,
        second: 0,
        microsecond: 0,
        fold: 0,
        tz: None,
        class: TimeClass::Eos,
    }
}

impl WindowFields {
    /// The fields of an instance of `TimeWindow` or `ValueTimeWindow`.
    pub fn of(instance: &ModelInstance) -> Self {
        let field = |name: &str| instance.get(name).cloned().unwrap_or(Value::None);
        let (start, start_error) = match instance.getattr("start_time").map(clock_of) {
            Ok(Ok(time)) => (time, None),
            Ok(Err(error)) | Err(error) => (midnight(), Some(error)),
        };
        let (end, end_error) = match field("end_time") {
            Value::None => (None, None),
            value => match clock_of(&value) {
                Ok(time) => (Some(time), None),
                Err(error) => (None, Some(error)),
            },
        };
        let duration_value = field("duration");
        let (duration, foreign_duration) = match as_duration(&duration_value) {
            Some(d) => (d.clone(), None),
            None => (zero_duration(), Some(duration_value)),
        };
        let (date, never_date) = match field("date") {
            Value::None => (None, false),
            value => match pt::objects::as_date(&value) {
                Some(date) => (Some(*date), false),
                None => (None, true),
            },
        };
        // A date-time start or end gives its clock to the methods, but no `Time` to hold.
        let end_time = field("end_time");
        let clocks = as_time(&field("start_time")).is_some()
            && (matches!(end_time, Value::None) || as_time(&end_time).is_some());
        let exact = clocks
            && matches!(
                field("day_of_week"),
                Value::None | Value::Int(Int::Small(_)) | Value::Str(_)
            )
            && matches!(field("month"), Value::None | Value::Int(Int::Small(_)))
            && matches!(field("locale"), Value::None | Value::Str(_));
        // A weekday that equals no int never matches; a name keeps its text.
        let day_of_week = match field("day_of_week") {
            Value::None => None,
            Value::Str(name) => Some(DayOfWeek::Str(name)),
            value => match equal_int(&value) {
                NEVER => Some(DayOfWeek::Str(String::new())),
                i => Some(DayOfWeek::Int(i)),
            },
        };
        let month = match field("month") {
            Value::None => None,
            value => Some(equal_int(&value)),
        };
        let locale = match field("locale") {
            Value::Str(locale) => Some(locale),
            _ => None,
        };
        Self {
            plain: TimeWindow {
                start_time: start,
                duration,
                end_time: end,
                day_of_week,
                date,
                month,
                locale,
            },
            start_time: start_error,
            end_time: end_error,
            duration: foreign_duration,
            never_date,
            exact,
        }
    }

    /// The plain window, if no field is foreign.
    pub fn window(&self) -> Option<&TimeWindow> {
        let foreign = self.start_time.is_some()
            || self.end_time.is_some()
            || self.duration.is_some()
            || self.never_date;
        (!foreign).then_some(&self.plain)
    }

    /// `_matches_start_date(start_date)`.
    ///
    /// # Errors
    ///
    /// Those of [`TimeWindow::matches_start_date`].
    pub fn matches_start_date(&self, start_date: &DateTime) -> Result<bool, PyErrorValue> {
        if self.never_date {
            return Ok(false);
        }
        self.plain
            .matches_start_date(start_date)
            .map_err(|e| exception(&e))
    }

    /// `_window_start_end(reference_date)`: with a foreign `start_time` the error of
    /// `start_time.hour`, with a foreign `duration` the `TypeError` of `start +
    /// self.duration`, with a foreign `end_time` the error of `end_time.hour`.
    ///
    /// # Errors
    ///
    /// Those and the errors of [`TimeWindow::window_start_end`].
    pub fn window_start_end(
        &self,
        reference_date: &DateTime,
    ) -> Result<(DateTime, DateTime), PyErrorValue> {
        // Python's order: `start_of_day(reference_date)`, the clock of `start_time`,
        // `start + self.duration`, and only then the clock of `end_time`.
        eos_time::datetimeutil::start_of_day(reference_date)
            .map_err(|e| pt::value::exception(&e))?;
        if let Some(error) = &self.start_time {
            return Err(error.clone());
        }
        let without_end = TimeWindow {
            end_time: None,
            ..self.plain.clone()
        };
        if let Some(duration) = &self.duration {
            let (start, _) = without_end
                .window_start_end(reference_date)
                .map_err(|e| exception(&e))?;
            return Err(PyErrorValue {
                class: "TypeError".into(),
                message: format!(
                    "unsupported operand type(s) for +: '{}' and '{}'",
                    type_name(&pt::objects::from_datetime(start)),
                    type_name(duration)
                ),
            });
        }
        if let Some(error) = &self.end_time {
            without_end
                .window_start_end(reference_date)
                .map_err(|e| exception(&e))?;
            return Err(error.clone());
        }
        self.plain
            .window_start_end(reference_date)
            .map_err(|e| exception(&e))
    }

    /// `contains(date_time, duration)`.
    ///
    /// # Errors
    ///
    /// Those of [`TimeWindow::contains`]; for a foreign field the error where Python reads
    /// it: `self.duration.total_seconds()` first, the clock of the window once a start day
    /// matches.
    pub fn contains(
        &self,
        date_time: &DateTime,
        duration: Option<&Duration>,
    ) -> Result<bool, PyErrorValue> {
        if let Some(window) = self.window() {
            return window
                .contains(date_time, duration)
                .map_err(|e| exception(&e));
        }
        if let Some(foreign) = &self.duration {
            return Err(no_attribute(foreign, "total_seconds"));
        }
        let days = (self.plain.duration.total_seconds() / 86400.0).ceil() + 1.0;
        let days_back = if days > 1.0 { days as i64 } else { 1 };
        for offset in 0..=days_back {
            let start_day = start_day(date_time, offset)?;
            if self.matches_start_date(&start_day)? {
                self.window_start_end(&start_day)?;
            }
        }
        Ok(false)
    }

    /// `reference_date`, or `pendulum.today()` for `None`; `None` where the date does not
    /// match; else the window on it (which raises for a foreign field).
    fn reached(&self, reference_date: Option<&DateTime>) -> Result<Option<DateTime>, PyErrorValue> {
        let reference = match reference_date {
            Some(d) => d.clone(),
            None => today()?,
        };
        if !self.matches_start_date(&reference)? {
            return Ok(None);
        }
        self.window_start_end(&reference)?;
        Ok(Some(reference))
    }

    /// `earliest_start_time(duration, reference_date)`.
    ///
    /// # Errors
    ///
    /// Those of [`TimeWindow::earliest_start_time`] and of a foreign field.
    pub fn earliest_start_time(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<Option<DateTime>, PyErrorValue> {
        if let Some(window) = self.window() {
            return window
                .earliest_start_time(duration, reference_date)
                .map_err(|e| exception(&e));
        }
        let Some(reference) = self.reached(reference_date)? else {
            return Ok(None);
        };
        self.plain
            .earliest_start_time(duration, Some(&reference))
            .map_err(|e| exception(&e))
    }

    /// `latest_start_time(duration, reference_date)`.
    ///
    /// # Errors
    ///
    /// Those of [`TimeWindow::latest_start_time`] and of a foreign field.
    pub fn latest_start_time(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<Option<DateTime>, PyErrorValue> {
        if let Some(window) = self.window() {
            return window
                .latest_start_time(duration, reference_date)
                .map_err(|e| exception(&e));
        }
        let Some(reference) = self.reached(reference_date)? else {
            return Ok(None);
        };
        self.plain
            .latest_start_time(duration, Some(&reference))
            .map_err(|e| exception(&e))
    }

    /// `can_fit_duration(duration, reference_date)`.
    ///
    /// # Errors
    ///
    /// Those of [`Self::earliest_start_time`].
    pub fn can_fit_duration(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<bool, PyErrorValue> {
        Ok(self
            .earliest_start_time(duration, reference_date)?
            .is_some())
    }

    /// `available_duration(reference_date)`.
    ///
    /// # Errors
    ///
    /// Those of [`TimeWindow::available_duration`] and of a foreign field.
    pub fn available_duration(
        &self,
        reference_date: Option<&DateTime>,
    ) -> Result<Option<Duration>, PyErrorValue> {
        if let Some(window) = self.window() {
            return window
                .available_duration(reference_date)
                .map_err(|e| exception(&e));
        }
        let Some(reference) = self.reached(reference_date)? else {
            return Ok(None);
        };
        self.plain
            .available_duration(Some(&reference))
            .map_err(|e| exception(&e))
    }
}

/// `type(value).__name__` as an operator's `TypeError` writes it (`tp_name`).
fn type_name(value: &Value) -> String {
    match value {
        Value::Ext(ext) => tp_name(ext.0.as_ref()),
        other => other.type_name(),
    }
}

/// `start_of_day(date_time).subtract(days=offset)` of `contains`.
fn start_day(date_time: &DateTime, offset: i64) -> Result<DateTime, PyErrorValue> {
    if date_time.class == DtClass::Stdlib {
        return Err(PyErrorValue {
            class: "AttributeError".into(),
            message: "'datetime.datetime' object has no attribute 'subtract'".into(),
        });
    }
    let py = |e: eos_time::error::PyError| pt::value::exception(&e);
    let day = eos_time::datetimeutil::start_of_day(date_time).map_err(py)?;
    day.subtract(&Units {
        days: Num::Int(offset),
        ..Units::default()
    })
    .map_err(py)
}

/// `pendulum.today()`: `now("local").start_of("day")`.
fn today() -> Result<DateTime, PyErrorValue> {
    let py = |e: eos_time::error::PyError| pt::value::exception(&e);
    DateTime::now(&TzArg::Local)
        .and_then(|now| now.start_of("day"))
        .map_err(py)
}

// ---------------------------------------------------------------- sequences

/// Whether a class is `TimeWindow` of this module or derives from it.
fn is_window_class(class: &ModelClass) -> bool {
    derives_from(class, TIME_WINDOW)
}

/// An item of `windows`: a window, or a value that `model_construct` or `add_window`
/// (which validates nothing) put there.
#[derive(Clone, Debug)]
pub enum Item {
    /// An instance of `TimeWindow` or of a subclass: its fields and what reading its
    /// `value` gives (the `AttributeError` of a `TimeWindow`).
    Window {
        /// The fields.
        fields: Box<WindowFields>,
        /// `window.value`.
        value: Result<Value, PyErrorValue>,
    },
    /// Any other value: each method of a window is an `AttributeError` on it.
    Other(Value),
}

impl Item {
    /// The item of a value of `windows`.
    pub fn of(value: &Value) -> Self {
        match value {
            Value::Model(model) if is_window_class(&model.class) => Self::Window {
                fields: Box::new(WindowFields::of(model)),
                value: model.getattr("value").cloned(),
            },
            other => Self::Other(other.clone()),
        }
    }

    /// The plain window, for a window none of whose fields is foreign.
    pub fn plain(&self) -> Option<&TimeWindow> {
        match self {
            Self::Window { fields, .. } => fields.window(),
            Self::Other(_) => None,
        }
    }

    fn fields(&self, method: &str) -> Result<&WindowFields, PyErrorValue> {
        match self {
            Self::Window { fields, .. } => Ok(fields),
            Self::Other(value) => Err(no_attribute(value, method)),
        }
    }

    fn contains(
        &self,
        date_time: &DateTime,
        duration: Option<&Duration>,
    ) -> Result<bool, PyErrorValue> {
        self.fields("contains")?.contains(date_time, duration)
    }

    /// `item.value`.
    fn value(&self) -> Result<&Value, PyErrorValue> {
        match self {
            Self::Window { value, .. } => value.as_ref().map_err(Clone::clone),
            Self::Other(other) => Err(no_attribute(other, "value")),
        }
    }

    /// The plain window that holds every field of the instance, for a conversion.
    fn exact(&self) -> Option<&TimeWindow> {
        match self {
            Self::Window { fields, .. } if fields.exact => fields.window(),
            _ => None,
        }
    }

    /// The plain value window that holds every field, for a conversion.
    fn exact_value(&self) -> Option<ValueTimeWindow> {
        self.exact()?;
        self.plain_value()
    }

    /// The plain value window, for a plain window whose `value` is a float or `None`.
    fn plain_value(&self) -> Option<ValueTimeWindow> {
        let value = match self.value() {
            Ok(Value::None) => None,
            Ok(Value::Float(f)) => Some(*f),
            _ => return None,
        };
        self.plain().map(|window| ValueTimeWindow {
            window: window.clone(),
            value,
        })
    }

    /// `int(item.value)` of an item whose `value` is not `None`.
    fn cycle(&self) -> Result<Option<Cycle>, PyErrorValue> {
        match self.value()? {
            Value::None => Ok(None),
            value => Cycle::of(number(value, true)?)
                .map(Some)
                .map_err(|e| exception(&e)),
        }
    }
}

/// The float of a number that `model_construct` put in `value`: a float, a bool or an int
/// (with `cycle`, `int()` comes next, and an int beyond 2**53 has no float that keeps it).
///
/// # Errors
///
/// `NotImplementedError` for a value of another type, and for an int that the float does
/// not hold: what numpy (or `int()`) makes of it is not ported.
fn number(value: &Value, cycle: bool) -> Result<f64, PyErrorValue> {
    const EXACT: i64 = 1 << 53;
    #[allow(clippy::cast_precision_loss)] // `float(int)`: the nearest float, ties to even
    match value {
        Value::Float(f) => Ok(*f),
        Value::Bool(b) => Ok(f64::from(u8::from(*b))),
        Value::Int(Int::Small(i)) if !cycle || (-EXACT..=EXACT).contains(i) => Ok(*i as f64),
        other => Err(PyErrorValue {
            class: "NotImplementedError".into(),
            message: format!("a value of type {} has no Rust form", other.type_name()),
        }),
    }
}

/// A window of the plain sequence, with its place in `windows`.
#[derive(Clone, Debug)]
struct Slot {
    window: TimeWindow,
    index: usize,
}

impl AsWindow for Slot {
    fn window(&self) -> &TimeWindow {
        &self.window
    }
}

/// A window that never matches a start date (`month` equals no month) and reads no field
/// that a date-time may lack: what a foreign item is to the plain sequence once its own
/// calls have not raised.
fn never_window() -> TimeWindow {
    TimeWindow {
        start_time: midnight(),
        duration: zero_duration(),
        end_time: None,
        day_of_week: None,
        date: None,
        month: Some(NEVER),
        locale: None,
    }
}

/// What a step of the grid raised: the error of an item, carried through the grid of
/// `eos-timewindow`.
#[derive(Default)]
struct Carried(Option<PyErrorValue>);

impl Carried {
    /// The error for the grid, keeping the item's.
    fn carry(&mut self, error: PyErrorValue) -> Error {
        self.0 = Some(error);
        Error::new(Kind::RuntimeError, "an error of an item of the sequence")
    }

    /// The item's error if one was carried, else the grid's.
    fn error(self, error: &Error) -> PyErrorValue {
        self.0.unwrap_or_else(|| exception(error))
    }
}

/// The windows of a sequence instance as its methods read them.
///
/// A sequence whose items are all windows without foreign fields is the plain
/// [`TimeWindowSequence`] of `eos-timewindow`, whose methods are called. Otherwise each
/// method first makes the calls of the reference on the items in its order and raises the
/// first error; when none raises, a foreign item has returned `None` or `False` as a window
/// that does not apply, and the plain sequence with such a window in its place gives the
/// result.
#[derive(Clone, Debug)]
pub struct SequenceFields {
    /// The items of `windows`, in order.
    pub items: Vec<Item>,
    /// The class of the instance.
    pub class: SequenceClass,
}

/// The class of a sequence instance, for the methods it has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SequenceClass {
    /// `TimeWindowSequence` or `TimeWindowSequence[ValueTimeWindow]` (named).
    Base(String),
    /// `ValueTimeWindowSequence`: `to_array` and `to_series` give the values.
    Value,
    /// `CycleTimeWindowSequence`: also the cycle methods.
    Cycle,
}

impl SequenceClass {
    /// The class of `class`, by the classes of this module it is or derives from.
    pub fn of(class: &ModelClass) -> Self {
        let derives = |name: &str| derives_from(class, name);
        if derives(CYCLE_TIME_WINDOW_SEQUENCE) {
            Self::Cycle
        } else if derives(VALUE_TIME_WINDOW_SEQUENCE) {
            Self::Value
        } else {
            Self::Base(class.name.clone())
        }
    }

    /// Whether `to_array` and `to_series` are those of `ValueTimeWindowSequence`.
    fn has_values(&self) -> bool {
        !matches!(self, Self::Base(_))
    }

    /// The `AttributeError` of a method of a subclass on an instance of `self`.
    fn lacks(&self, method: &str) -> PyErrorValue {
        let name = match self {
            Self::Base(name) => name.as_str(),
            Self::Value => VALUE_TIME_WINDOW_SEQUENCE,
            Self::Cycle => CYCLE_TIME_WINDOW_SEQUENCE,
        };
        PyErrorValue {
            class: "AttributeError".into(),
            message: format!("'{name}' object has no attribute '{method}'"),
        }
    }
}

/// Whether `class` is the class `name` of this module or derives from it.
fn derives_from(class: &ModelClass, name: &str) -> bool {
    (class.name == name && class.module.as_deref() == Some(MODULE))
        || class.bases.iter().any(|base| derives_from(base, name))
}

impl SequenceFields {
    /// The items of `instance.windows`.
    ///
    /// # Errors
    ///
    /// The `AttributeError` of a missing `windows`; `NotImplementedError` for a value of
    /// `windows` that is no list or tuple (only `model_construct` puts one there).
    pub fn of(instance: &ModelInstance) -> Result<Self, PyErrorValue> {
        match instance.getattr("windows")? {
            Value::List(items) | Value::Tuple(items) => Ok(Self {
                items: items.iter().map(Item::of).collect(),
                class: SequenceClass::of(&instance.class),
            }),
            other => Err(PyErrorValue {
                class: "NotImplementedError".into(),
                message: format!("windows of type {} have no Rust form", other.type_name()),
            }),
        }
    }

    /// The plain sequence, if every item is a plain window.
    fn plain(&self) -> Option<TimeWindowSequence<Slot>> {
        self.items
            .iter()
            .enumerate()
            .map(|(index, item)| {
                item.plain().map(|window| Slot {
                    window: window.clone(),
                    index,
                })
            })
            .collect::<Option<Vec<_>>>()
            .map(TimeWindowSequence::new)
    }

    /// The plain sequence with [`never_window`] in place of each foreign item.
    fn slots(&self) -> TimeWindowSequence<Slot> {
        TimeWindowSequence::new(
            self.items
                .iter()
                .enumerate()
                .map(|(index, item)| Slot {
                    window: item.plain().cloned().unwrap_or_else(never_window),
                    index,
                })
                .collect(),
        )
    }

    /// `len(sequence)`.
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// `not sequence.windows`.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// `sequence[index]`: the place of the item in `windows`.
    ///
    /// # Errors
    ///
    /// `IndexError("list index out of range")`.
    pub fn get(&self, index: i64) -> Result<usize, PyErrorValue> {
        self.slots()
            .get(index)
            .map(|slot| slot.index)
            .map_err(|e| exception(&e))
    }

    /// `contains(date_time, duration)`: any window contains it.
    ///
    /// # Errors
    ///
    /// Those of the windows, in their order.
    pub fn contains(
        &self,
        date_time: &DateTime,
        duration: Option<&Duration>,
    ) -> Result<bool, PyErrorValue> {
        if let Some(plain) = self.plain() {
            return plain
                .contains(date_time, duration)
                .map_err(|e| exception(&e));
        }
        for item in &self.items {
            if item.contains(date_time, duration)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The reference date of a method that defaults it once for all windows.
    fn reference(reference_date: Option<&DateTime>) -> Result<DateTime, PyErrorValue> {
        match reference_date {
            Some(d) => Ok(d.clone()),
            None => today(),
        }
    }

    /// The calls of `earliest_start_time` (or `latest_start_time`) on every item.
    fn starts(
        &self,
        latest: bool,
        duration: &Duration,
        reference: &DateTime,
    ) -> Result<(), PyErrorValue> {
        let method = if latest {
            "latest_start_time"
        } else {
            "earliest_start_time"
        };
        for item in &self.items {
            let fields = item.fields(method)?;
            if latest {
                fields.latest_start_time(duration, Some(reference))?;
            } else {
                fields.earliest_start_time(duration, Some(reference))?;
            }
        }
        Ok(())
    }

    /// `earliest_start_time(duration, reference_date)`: the smallest of the windows.
    ///
    /// # Errors
    ///
    /// Those of the windows and of the comparison.
    pub fn earliest_start_time(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<Option<DateTime>, PyErrorValue> {
        if let Some(plain) = self.plain() {
            return plain
                .earliest_start_time(duration, reference_date)
                .map_err(|e| exception(&e));
        }
        let reference = Self::reference(reference_date)?;
        self.starts(false, duration, &reference)?;
        self.slots()
            .earliest_start_time(duration, Some(&reference))
            .map_err(|e| exception(&e))
    }

    /// `latest_start_time(duration, reference_date)`: the largest of the windows.
    ///
    /// # Errors
    ///
    /// Those of the windows and of the comparison.
    pub fn latest_start_time(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<Option<DateTime>, PyErrorValue> {
        if let Some(plain) = self.plain() {
            return plain
                .latest_start_time(duration, reference_date)
                .map_err(|e| exception(&e));
        }
        let reference = Self::reference(reference_date)?;
        self.starts(true, duration, &reference)?;
        self.slots()
            .latest_start_time(duration, Some(&reference))
            .map_err(|e| exception(&e))
    }

    /// `can_fit_duration(duration, reference_date)`: any window fits it.
    ///
    /// # Errors
    ///
    /// Those of the windows, in their order.
    pub fn can_fit_duration(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<bool, PyErrorValue> {
        if let Some(plain) = self.plain() {
            return plain
                .can_fit_duration(duration, reference_date)
                .map_err(|e| exception(&e));
        }
        for item in &self.items {
            if item
                .fields("can_fit_duration")?
                .can_fit_duration(duration, reference_date)?
            {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The calls of `available_duration` on every item.
    fn availables(&self, reference: &DateTime) -> Result<(), PyErrorValue> {
        for item in &self.items {
            item.fields("available_duration")?
                .available_duration(Some(reference))?;
        }
        Ok(())
    }

    /// `available_duration(reference_date)`: the sum of the windows that apply.
    ///
    /// # Errors
    ///
    /// Those of the windows and of the sum.
    pub fn available_duration(
        &self,
        reference_date: Option<&DateTime>,
    ) -> Result<Option<Duration>, PyErrorValue> {
        if let Some(plain) = self.plain() {
            return plain
                .available_duration(reference_date)
                .map_err(|e| exception(&e));
        }
        let reference = Self::reference(reference_date)?;
        self.availables(&reference)?;
        self.slots()
            .available_duration(Some(&reference))
            .map_err(|e| exception(&e))
    }

    /// `get_applicable_windows(reference_date)`: the places of the windows that apply.
    ///
    /// # Errors
    ///
    /// Those of the windows.
    pub fn get_applicable_windows(
        &self,
        reference_date: Option<&DateTime>,
    ) -> Result<Vec<usize>, PyErrorValue> {
        let places = |found: Vec<&Slot>| found.into_iter().map(|slot| slot.index).collect();
        if let Some(plain) = self.plain() {
            return plain
                .get_applicable_windows(reference_date)
                .map(places)
                .map_err(|e| exception(&e));
        }
        let reference = Self::reference(reference_date)?;
        self.availables(&reference)?;
        self.slots()
            .get_applicable_windows(Some(&reference))
            .map(places)
            .map_err(|e| exception(&e))
    }

    /// `find_windows_for_duration(duration, reference_date)`: the places of the windows
    /// that fit it.
    ///
    /// # Errors
    ///
    /// Those of the windows.
    pub fn find_windows_for_duration(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<Vec<usize>, PyErrorValue> {
        let places = |found: Vec<&Slot>| found.into_iter().map(|slot| slot.index).collect();
        if let Some(plain) = self.plain() {
            return plain
                .find_windows_for_duration(duration, reference_date)
                .map(places)
                .map_err(|e| exception(&e));
        }
        let reference = Self::reference(reference_date)?;
        for item in &self.items {
            item.fields("can_fit_duration")?
                .can_fit_duration(duration, Some(&reference))?;
        }
        self.slots()
            .find_windows_for_duration(duration, Some(&reference))
            .map(places)
            .map_err(|e| exception(&e))
    }

    /// `get_all_possible_start_times(duration, reference_date)`: `(earliest, latest,
    /// place)` of each window that has both.
    ///
    /// # Errors
    ///
    /// Those of the windows.
    pub fn get_all_possible_start_times(
        &self,
        duration: &Duration,
        reference_date: Option<&DateTime>,
    ) -> Result<Vec<(DateTime, DateTime, usize)>, PyErrorValue> {
        let places = |found: Vec<(DateTime, DateTime, &Slot)>| {
            found
                .into_iter()
                .map(|(earliest, latest, slot)| (earliest, latest, slot.index))
                .collect()
        };
        if let Some(plain) = self.plain() {
            return plain
                .get_all_possible_start_times(duration, reference_date)
                .map(places)
                .map_err(|e| exception(&e));
        }
        let reference = Self::reference(reference_date)?;
        for item in &self.items {
            item.fields("earliest_start_time")?
                .earliest_start_time(duration, Some(&reference))?;
            item.fields("latest_start_time")?
                .latest_start_time(duration, Some(&reference))?;
        }
        self.slots()
            .get_all_possible_start_times(duration, Some(&reference))
            .map(places)
            .map_err(|e| exception(&e))
    }

    /// The grid of `to_array` and `to_series` of a sequence with a foreign item: 1.0 where
    /// an item contains the step, the items called in order.
    fn foreign_grid(&self, grid: &GridArgs<'_>) -> Result<(Vec<DateTime>, Vec<f64>), PyErrorValue> {
        let mut carried = Carried::default();
        let walked = context_grid(
            grid.start_datetime,
            grid.end_datetime,
            grid.interval,
            grid.boundary,
            grid.align_to_interval,
            |current| {
                for item in &self.items {
                    match item.contains(current, None) {
                        Ok(true) => return Ok(Some(1.0)),
                        Ok(false) => {}
                        Err(error) => return Err(carried.carry(error)),
                    }
                }
                Ok(Some(0.0))
            },
        );
        walked.map_err(|e| carried.error(&e))
    }

    /// `to_array(start_datetime, end_datetime, interval, dropna, boundary,
    /// align_to_interval)` of the class of the instance (that of `ValueTimeWindowSequence`
    /// gives the values).
    ///
    /// # Errors
    ///
    /// Those of [`TimeWindowSequence::to_array`] (or
    /// [`ValueTimeWindowSequence::to_array`]) and of the windows.
    pub fn to_array(&self, grid: &GridArgs<'_>) -> Result<Vec<f64>, PyErrorValue> {
        if self.class.has_values() {
            return self.value_to_array(grid);
        }
        if let Some(plain) = self.plain() {
            return plain
                .to_array(
                    grid.start_datetime,
                    grid.end_datetime,
                    grid.interval,
                    grid.dropna,
                    grid.boundary,
                    grid.align_to_interval,
                )
                .map_err(|e| exception(&e));
        }
        self.foreign_grid(grid).map(|(_, values)| values)
    }

    /// `to_series(...)` up to the `pd.Series`: its `timestamps` and `values`.
    ///
    /// # Errors
    ///
    /// As [`Self::to_array`].
    // WAITING (eos-pandas-time): `pd.Series(values, index=pd.DatetimeIndex(timestamps),
    // dtype=np.float64)`.
    pub fn to_series(
        &self,
        grid: &GridArgs<'_>,
    ) -> Result<(Vec<DateTime>, Vec<f64>), PyErrorValue> {
        if self.class.has_values() {
            return self.value_to_series(grid);
        }
        if let Some(plain) = self.plain() {
            return plain
                .to_series(
                    grid.start_datetime,
                    grid.end_datetime,
                    grid.interval,
                    grid.dropna,
                    grid.boundary,
                    grid.align_to_interval,
                )
                .map_err(|e| exception(&e));
        }
        self.foreign_grid(grid)
    }

    /// The plain value windows, if every item is a plain window with a float or `None`
    /// value.
    fn plain_values(&self) -> Option<Vec<ValueTimeWindow>> {
        self.items.iter().map(Item::plain_value).collect()
    }

    /// The plain cycle sequence, as [`Self::plain_values`].
    fn plain_cycles(&self) -> Option<CycleTimeWindowSequence> {
        self.plain_values().map(CycleTimeWindowSequence::new)
    }

    /// The plain sequence of `eos-timewindow` that the ports of the users take
    /// (`eos-objective`'s reserve windows), or `None` if an item is no plain window: a
    /// validated instance always has one.
    pub fn to_plain(&self) -> Option<TimeWindowSequence> {
        self.items
            .iter()
            .map(|item| item.exact().cloned())
            .collect::<Option<Vec<_>>>()
            .map(TimeWindowSequence::new)
    }

    /// The plain value sequence, or `None` if an item is no plain window with a float or
    /// `None` value; its `sequence` is the `TimeWindowSequence<ValueTimeWindow>` of
    /// `eos-objective`.
    pub fn to_plain_values(&self) -> Option<ValueTimeWindowSequence> {
        self.items
            .iter()
            .map(Item::exact_value)
            .collect::<Option<Vec<_>>>()
            .map(ValueTimeWindowSequence::new)
    }

    /// The windows for the reserve of `eos-objective` (`reserve_window_percent`, which
    /// reads `getattr(window, "value", None)` and `float()` of it): every item a plain
    /// window, a `TimeWindow` as a value window without value, a value of a float, an int
    /// or a bool as its float; `None` for an item that is no plain window or a value of
    /// another type.
    pub fn to_reserve_windows(&self) -> Option<TimeWindowSequence<ValueTimeWindow>> {
        self.items
            .iter()
            .map(|item| {
                let window = item.exact()?.clone();
                let value = match item.value() {
                    Err(_) | Ok(Value::None) => None,
                    Ok(value) => Some(number(value, false).ok()?),
                };
                Some(ValueTimeWindow { window, value })
            })
            .collect::<Option<Vec<_>>>()
            .map(TimeWindowSequence::new)
    }

    /// The plain cycle sequence that `eos-appliance` takes, as [`Self::to_plain_values`].
    pub fn to_plain_cycles(&self) -> Option<CycleTimeWindowSequence> {
        self.to_plain_values()
            .map(|values| CycleTimeWindowSequence::new(values.sequence.windows))
    }

    /// The `AttributeError` of a method of `ValueTimeWindowSequence` (or, with `cycle`, of
    /// `CycleTimeWindowSequence`) that the class of the instance lacks.
    fn require(&self, method: &str, cycle: bool) -> Result<(), PyErrorValue> {
        match self.class {
            SequenceClass::Cycle => Ok(()),
            SequenceClass::Value if !cycle => Ok(()),
            _ => Err(self.class.lacks(method)),
        }
    }

    /// `ValueTimeWindowSequence.get_value_for_datetime(dt)`: `window.value or 0.0` of the
    /// first window that contains `dt` (the value itself, of whatever type
    /// `model_construct` gave it), else `0.0`.
    ///
    /// # Errors
    ///
    /// Those of the windows, and the `AttributeError` of an item without `value`.
    pub fn get_value_for_datetime(&self, dt: &DateTime) -> Result<Value, PyErrorValue> {
        self.require("get_value_for_datetime", false)?;
        if let Some(windows) = self.plain_values() {
            return ValueTimeWindowSequence::new(windows)
                .get_value_for_datetime(dt)
                .map(Value::Float)
                .map_err(|e| exception(&e));
        }
        for item in &self.items {
            if item.contains(dt, None)? {
                let value = item.value()?;
                return Ok(if truthy(value)? {
                    value.clone()
                } else {
                    Value::Float(0.0)
                });
            }
        }
        Ok(Value::Float(0.0))
    }

    /// The grid of `ValueTimeWindowSequence.to_array` and `to_series` of a sequence with a
    /// foreign item: the steps are walked first, then `np.array(result,
    /// dtype=np.float64)` converts the values.
    fn value_grid(&self, grid: &GridArgs<'_>) -> Result<(Vec<DateTime>, Vec<f64>), PyErrorValue> {
        let mut carried = Carried::default();
        let mut unconvertible: Option<PyErrorValue> = None;
        let walked = context_grid(
            grid.start_datetime,
            grid.end_datetime,
            grid.interval,
            grid.boundary,
            grid.align_to_interval,
            |current| {
                for item in &self.items {
                    match item.contains(current, None) {
                        Ok(true) => {
                            let value = item.value().map_err(|e| carried.carry(e))?;
                            return Ok(match value {
                                Value::None if grid.dropna => None,
                                Value::None => Some(f64::NAN),
                                value => Some(number(value, false).unwrap_or_else(|e| {
                                    unconvertible.get_or_insert(e);
                                    f64::NAN
                                })),
                            });
                        }
                        Ok(false) => {}
                        Err(error) => return Err(carried.carry(error)),
                    }
                }
                Ok(Some(0.0))
            },
        );
        let walked = walked.map_err(|e| carried.error(&e))?;
        unconvertible.map_or(Ok(walked), Err)
    }

    /// `ValueTimeWindowSequence.to_array(...)`: the value of the first window that contains
    /// a step, `0.0` where none does, `NaN` (or, with `dropna`, no step) for a `None`
    /// value.
    fn value_to_array(&self, grid: &GridArgs<'_>) -> Result<Vec<f64>, PyErrorValue> {
        if let Some(windows) = self.plain_values() {
            return ValueTimeWindowSequence::new(windows)
                .to_array(
                    grid.start_datetime,
                    grid.end_datetime,
                    grid.interval,
                    grid.dropna,
                    grid.boundary,
                    grid.align_to_interval,
                )
                .map_err(|e| exception(&e));
        }
        self.value_grid(grid).map(|(_, values)| values)
    }

    /// `ValueTimeWindowSequence.to_series(...)` up to the `pd.Series`.
    // WAITING (eos-pandas-time): the `pd.Series`.
    fn value_to_series(
        &self,
        grid: &GridArgs<'_>,
    ) -> Result<(Vec<DateTime>, Vec<f64>), PyErrorValue> {
        if let Some(windows) = self.plain_values() {
            return ValueTimeWindowSequence::new(windows)
                .to_series(
                    grid.start_datetime,
                    grid.end_datetime,
                    grid.interval,
                    grid.dropna,
                    grid.boundary,
                    grid.align_to_interval,
                )
                .map_err(|e| exception(&e));
        }
        self.value_grid(grid)
    }

    /// `{int(window.value) for window in windows if window.value is not None}`, in the
    /// order first seen.
    fn cycle_set(&self) -> Result<Vec<Cycle>, PyErrorValue> {
        let mut cycles = Vec::new();
        for item in &self.items {
            if let Some(cycle) = item.cycle()?
                && !cycles.contains(&cycle)
            {
                cycles.push(cycle);
            }
        }
        Ok(cycles)
    }

    /// `CycleTimeWindowSequence.cycle_indices()`.
    ///
    /// # Errors
    ///
    /// The `AttributeError` of an item without `value`, those of `int()` of the values.
    pub fn cycle_indices(&self) -> Result<Vec<Cycle>, PyErrorValue> {
        self.require("cycle_indices", true)?;
        if let Some(plain) = self.plain_cycles() {
            return plain.cycle_indices().map_err(|e| exception(&e));
        }
        let mut cycles = self.cycle_set()?;
        cycles.sort_by(|a, b| a.order(*b));
        Ok(cycles)
    }

    /// `CycleTimeWindowSequence.num_cycles()`.
    ///
    /// # Errors
    ///
    /// Those of [`Self::cycle_indices`].
    pub fn num_cycles(&self) -> Result<usize, PyErrorValue> {
        self.require("num_cycles", true)?;
        self.cycle_indices().map(|cycles| cycles.len())
    }

    /// `CycleTimeWindowSequence.cycle_windows(position)`: the places of the windows of the
    /// cycle at `position` of [`Self::cycle_indices`], none if there is no such cycle.
    ///
    /// # Errors
    ///
    /// Those of [`Self::cycle_indices`].
    pub fn cycle_windows(&self, position: i64) -> Result<Vec<usize>, PyErrorValue> {
        self.require("cycle_windows", true)?;
        let indices = self.cycle_indices()?;
        let Some(cycle) = usize::try_from(position).ok().and_then(|p| indices.get(p)) else {
            return Ok(Vec::new());
        };
        let mut places = Vec::new();
        for (place, item) in self.items.iter().enumerate() {
            if item.cycle()?.as_ref() == Some(cycle) {
                places.push(place);
            }
        }
        Ok(places)
    }

    /// The order of `sort_windows_by_start_time(reference_date)`: the places of the items
    /// in their new order.
    ///
    /// # Errors
    ///
    /// Those of the windows and of the comparison of their keys.
    pub fn sort_order(
        &self,
        reference_date: Option<&DateTime>,
    ) -> Result<Vec<usize>, PyErrorValue> {
        let order =
            |plain: TimeWindowSequence<Slot>| plain.windows.iter().map(|s| s.index).collect();
        if let Some(mut plain) = self.plain() {
            plain
                .sort_windows_by_start_time(reference_date)
                .map_err(|e| exception(&e))?;
            return Ok(order(plain));
        }
        let reference = Self::reference(reference_date)?;
        let zero = zero_duration();
        for item in &self.items {
            item.fields("earliest_start_time")?
                .earliest_start_time(&zero, Some(&reference))?;
        }
        let mut slots = self.slots();
        slots
            .sort_windows_by_start_time(Some(&reference))
            .map_err(|e| exception(&e))?;
        Ok(order(slots))
    }

    /// The place `remove_window(index)` pops.
    ///
    /// # Errors
    ///
    /// `IndexError("pop from empty list")`, `IndexError("pop index out of range")`.
    pub fn remove_place(&self, index: i64) -> Result<usize, PyErrorValue> {
        self.slots()
            .remove_window(index)
            .map(|slot| slot.index)
            .map_err(|e| exception(&e))
    }
}

/// The grid arguments of `to_array` and `to_series`.
#[derive(Clone, Copy, Debug)]
pub struct GridArgs<'a> {
    /// `start_datetime`.
    pub start_datetime: &'a DateTime,
    /// `end_datetime`.
    pub end_datetime: &'a DateTime,
    /// `interval`.
    pub interval: &'a Duration,
    /// `dropna`.
    pub dropna: bool,
    /// `boundary`.
    pub boundary: &'a str,
    /// `align_to_interval`.
    pub align_to_interval: bool,
}

// ---------------------------------------------------------------- cycles

/// The instance of a sequence value and its fields.
fn sequence_of<'a>(
    instance: &'a Value,
    method: &str,
) -> Result<(&'a ModelInstance, SequenceFields), PyErrorValue> {
    let Value::Model(model) = instance else {
        return Err(no_attribute(instance, method));
    };
    Ok((model, SequenceFields::of(model)?))
}

/// Whether the model validator leaves each item as it is: a `day_of_week` that is `None`
/// or an int (a bool is one) from 0 to 6. An item that is no model raises before it is
/// validated.
fn validation_free(model: &ModelInstance) -> bool {
    let Ok(Value::List(items) | Value::Tuple(items)) = model.getattr("windows") else {
        return false;
    };
    items.iter().all(|item| match item {
        Value::Model(window) => match window.get("day_of_week") {
            None | Some(Value::None | Value::Bool(_)) => true,
            Some(Value::Int(Int::Small(day))) => (0..=6).contains(day),
            Some(_) => false,
        },
        _ => true,
    })
}

/// The items of `windows` of a sequence instance for a change of an item in place, which a
/// tuple allows as well.
fn items_in_place(instance: &mut Value) -> Option<&mut Vec<Value>> {
    let Value::Model(model) = instance else {
        return None;
    };
    match model.dict.iter_mut().find(|(name, _)| name == "windows") {
        Some((_, Value::List(items) | Value::Tuple(items))) => Some(items),
        _ => None,
    }
}

/// `TimeWindowSequence[ValueTimeWindow](windows=[...])` of the items at `places`.
///
/// pydantic does not revalidate the fields of an instance, but the model validator
/// `validate_day_of_week_with_locale` runs on each, in order, and changes it in place (a
/// weekday name becomes its number, `day_of_week` joins the fields set). A `ValueError` of
/// an item is a line of the `ValidationError` of the generic class, raised after every item
/// was validated; any other exception leaves at once.
fn validate_selected(
    models: &Models,
    instance: &mut Value,
    places: &[usize],
) -> Result<(), PyErrorValue> {
    let names = models.day_name_refs();
    let Some(items) = items_in_place(instance) else {
        return Ok(());
    };
    let before: Vec<Value> = places
        .iter()
        .filter_map(|&place| items.get(place).cloned())
        .collect();
    let mut failed = false;
    for &place in places {
        let Some(item) = items.get_mut(place) else {
            continue;
        };
        match validate_day_of_week_with_locale(item, &names) {
            Ok(()) => {}
            Err(ModelError::Raised(error))
                if error.class == "ValueError" || error.class == "AssertionError" =>
            {
                failed = true;
            }
            Err(ModelError::Raised(error)) => return Err(error),
            Err(ModelError::Validation(_)) => failed = true,
        }
    }
    if !failed {
        return Ok(());
    }
    let mut data = Dict::new();
    data.insert(Value::Str("windows".into()), Value::List(before));
    Err(
        match model::model_validate(&models.value_windows_generic, &Value::Dict(data), None) {
            Err(ModelError::Validation(error)) => PyErrorValue {
                class: "ValidationError".into(),
                message: error.to_string(),
            },
            Err(ModelError::Raised(error)) => error,
            Ok(_) => PyErrorValue {
                class: "NotImplementedError".into(),
                message: "a window failed its model validator alone but not in the sequence".into(),
            },
        },
    )
}

/// `CycleTimeWindowSequence.cycle_to_array(cycle, start_datetime, end_datetime, interval,
/// dropna, boundary, align_to_interval)` on a sequence instance: `to_array` of
/// `TimeWindowSequence[ValueTimeWindow]` of the windows whose `int(value)` is `cycle`;
/// `dropna` and `boundary` have no effect.
///
/// The windows of the cycle are validated by the generic class first (see
/// [`validate_selected`]), which changes them in place in `instance`. A sequence whose
/// windows are plain and need no change calls [`CycleTimeWindowSequence::cycle_to_array`].
///
/// # Errors
///
/// The `AttributeError` of a class without the method, those of the values, the
/// `ValidationError` of the selected windows, then those of
/// [`TimeWindowSequence::to_array`] and of the windows.
pub fn cycle_to_array(
    models: &Models,
    instance: &mut Value,
    cycle: Cycle,
    grid: &GridArgs<'_>,
) -> Result<Vec<f64>, PyErrorValue> {
    let places = {
        let (model, fields) = sequence_of(instance, "cycle_to_array")?;
        fields.require("cycle_to_array", true)?;
        if validation_free(model)
            && let Some(plain) = fields.plain_cycles()
        {
            return plain
                .cycle_to_array(
                    cycle,
                    grid.start_datetime,
                    grid.end_datetime,
                    grid.interval,
                    grid.dropna,
                    grid.boundary,
                    grid.align_to_interval,
                )
                .map_err(|e| exception(&e));
        }
        if grid.interval.total_seconds() <= 0.0 {
            return Ok(Vec::new());
        }
        let mut places = Vec::new();
        for (place, item) in fields.items.iter().enumerate() {
            if item.cycle()? == Some(cycle) {
                places.push(place);
            }
        }
        places
    };
    validate_selected(models, instance, &places)?;
    let (_, fields) = sequence_of(instance, "cycle_to_array")?;
    let windows = SequenceFields {
        items: places
            .iter()
            .filter_map(|&place| fields.items.get(place).cloned())
            .collect(),
        class: SequenceClass::Base(VALUE_WINDOWS_GENERIC.into()),
    };
    windows.to_array(&GridArgs {
        dropna: true,
        boundary: "context",
        ..*grid
    })
}

/// The order of `sorted()` of the cycles: a big cycle (beyond 64 bits) is below every small
/// one if negative, above if positive.
fn cycle_order(a: &Cycle, b: &Cycle) -> Ordering {
    match (*a, *b) {
        (Cycle::Int(x), Cycle::Int(y)) => x.cmp(&y),
        (Cycle::Big(x), Cycle::Big(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
        (Cycle::Big(x), Cycle::Int(_)) => {
            if x < 0.0 {
                Ordering::Less
            } else {
                Ordering::Greater
            }
        }
        (Cycle::Int(_), Cycle::Big(y)) => {
            if y < 0.0 {
                Ordering::Greater
            } else {
                Ordering::Less
            }
        }
    }
}

/// The wall-clock floor of `cycles_to_matrix`: `start` less `wall_s % interval_s`, where
/// `wall_s` is `hour * 3600 + minute * 60 + second + microsecond / 1_000_000`.
// The private `floor_to_interval` of `eos-timewindow`, repeated here: the plain crate has
// no public form of it yet.
fn floor_to_interval(start: &DateTime, interval_s: f64) -> Result<DateTime, PyErrorValue> {
    let n = start.n;
    let whole = i64::from(n.hour) * 3600 + i64::from(n.minute) * 60 + i64::from(n.second);
    #[allow(clippy::cast_precision_loss)] // the seconds of a day, exact in a float
    let wall_s = whole as f64 + f64::from(n.microsecond) / 1_000_000.0;
    let remainder_s = py::modulo(wall_s, interval_s).map_err(|e| PyErrorValue {
        class: "ZeroDivisionError".into(),
        message: e.to_string(),
    })?;
    if remainder_s == 0.0 {
        return Ok(start.clone());
    }
    if start.class == DtClass::Stdlib {
        return Err(PyErrorValue {
            class: "AttributeError".into(),
            message: "'datetime.datetime' object has no attribute 'subtract'".into(),
        });
    }
    start
        .subtract(&Units {
            seconds: Num::Float(remainder_s),
            ..Units::default()
        })
        .map_err(|e| pt::value::exception(&e))
}

/// `CycleTimeWindowSequence.cycles_to_matrix(start_datetime, end_datetime, interval)` on a
/// sequence instance: the sorted cycles and one row of [`cycle_to_array`] per cycle, from
/// the floored start without alignment.
///
/// The parts come in the reference's order: the floor of the start, the cycles, the number
/// of steps, `np.zeros`, then the rows in order (each validating the windows of its cycle in
/// place). Without cycles no date is read beyond the floor and the step count. A sequence
/// whose windows are plain and need no change calls
/// [`CycleTimeWindowSequence::cycles_to_matrix`].
///
/// # Errors
///
/// The `AttributeError` of a class without the method; those of the floor, of the values,
/// of the step count, of `np.zeros`, of the rows, and `ValueError("could not broadcast
/// input array from shape (n,) into shape (steps,)")`.
pub fn cycles_to_matrix(
    models: &Models,
    instance: &mut Value,
    start_datetime: &DateTime,
    end_datetime: &DateTime,
    interval: &Duration,
) -> Result<(Vec<Cycle>, NdArray<f64>), PyErrorValue> {
    let py = |e: Error| exception(&e);
    let time = |e: eos_time::error::PyError| pt::value::exception(&e);
    let fields = {
        let (model, fields) = sequence_of(instance, "cycles_to_matrix")?;
        fields.require("cycles_to_matrix", true)?;
        if validation_free(model)
            && let Some(plain) = fields.plain_cycles()
        {
            return plain
                .cycles_to_matrix(start_datetime, end_datetime, interval)
                .map_err(py);
        }
        fields
    };
    let interval_s = interval.total_seconds();
    let start = if interval_s > 0.0 {
        floor_to_interval(start_datetime, interval_s)?
    } else {
        start_datetime.clone()
    };
    let mut cycles = fields.cycle_set()?;
    cycles.sort_by(cycle_order);
    let steps = if interval_s > 0.0 {
        let span = end_datetime.minus_datetime(&start).map_err(time)?;
        py::ceil(span.total_seconds() / interval_s).map_err(|e| PyErrorValue {
            class: e.class_name().into(),
            message: e.to_string(),
        })?
    } else {
        0
    };
    let rows = i128::try_from(cycles.len()).unwrap_or(i128::MAX);
    let mut matrix =
        NdArray::try_filled_signed(&[rows, i128::from(steps)], 0.0).map_err(|e| py(e.into()))?;
    let width = matrix.shape().get(1).copied().unwrap_or(0);
    let grid = GridArgs {
        start_datetime: &start,
        end_datetime,
        interval,
        dropna: true,
        boundary: "context",
        align_to_interval: false,
    };
    for (row, cycle) in cycles.iter().enumerate() {
        let values = cycle_to_array(models, instance, *cycle, &grid)?;
        let Some(target) = matrix
            .as_mut_slice()
            .get_mut(row * width..(row + 1) * width)
        else {
            break;
        };
        if values.len() == width {
            target.copy_from_slice(&values);
        } else if let [value] = values[..] {
            target.fill(value);
        } else {
            return Err(PyErrorValue {
                class: "ValueError".into(),
                message: format!(
                    "could not broadcast input array from shape ({},) into shape ({width},)",
                    values.len()
                ),
            });
        }
    }
    Ok((cycles, matrix))
}

/// The items of `windows` of a sequence instance (a list, or a tuple of `model_construct`).
fn items_of<'a>(instance: &'a Value, method: &str) -> Result<&'a [Value], PyErrorValue> {
    let Value::Model(model) = instance else {
        return Err(no_attribute(instance, method));
    };
    match model.getattr("windows")? {
        Value::List(items) | Value::Tuple(items) => Ok(items),
        other => Err(PyErrorValue {
            class: "NotImplementedError".into(),
            message: format!("windows of type {} have no Rust form", other.type_name()),
        }),
    }
}

/// `sequence[index]`: the item of `windows`.
///
/// # Errors
///
/// The `IndexError` of the index; that `windows` is missing or no list or tuple.
pub fn getitem(instance: &Value, index: i64) -> Result<Value, PyErrorValue> {
    let (_, fields) = sequence_of(instance, "__getitem__")?;
    let out_of_range = || PyErrorValue {
        class: "IndexError".into(),
        message: if is_tuple(instance) {
            "tuple index out of range"
        } else {
            "list index out of range"
        }
        .into(),
    };
    let place = fields.get(index).map_err(|error| {
        if error.class == "IndexError" {
            out_of_range()
        } else {
            error
        }
    })?;
    items_of(instance, "__getitem__")?
        .get(place)
        .cloned()
        .ok_or_else(out_of_range)
}

/// `list(iter(sequence))`: the items of `windows`, in order.
///
/// # Errors
///
/// That `windows` is missing or no list or tuple.
pub fn iter(instance: &Value) -> Result<Vec<Value>, PyErrorValue> {
    items_of(instance, "__iter__").map(<[Value]>::to_vec)
}

/// Whether `windows` of a sequence instance is a tuple (only `model_construct` puts one
/// there; validation gives a list).
fn is_tuple(instance: &Value) -> bool {
    matches!(instance, Value::Model(model) if matches!(model.get("windows"), Some(Value::Tuple(_))))
}

/// The `AttributeError` of `windows.<method>` on a tuple.
fn tuple_lacks(method: &str) -> PyErrorValue {
    PyErrorValue {
        class: "AttributeError".into(),
        message: format!("'tuple' object has no attribute '{method}'"),
    }
}

/// The items of `windows` of a sequence instance, mutable, for the list method `method`.
fn windows_mut<'a>(
    instance: &'a mut Value,
    method: &str,
) -> Result<&'a mut Vec<Value>, PyErrorValue> {
    let Value::Model(model) = instance else {
        return Err(no_attribute(instance, "windows"));
    };
    let class = model.class.name.clone();
    match model.dict.iter_mut().find(|(name, _)| name == "windows") {
        Some((_, Value::List(items))) => Ok(items),
        Some((_, Value::Tuple(_))) => Err(tuple_lacks(method)),
        Some((_, other)) => Err(PyErrorValue {
            class: "NotImplementedError".into(),
            message: format!("windows of type {} have no Rust form", other.type_name()),
        }),
        None => Err(PyErrorValue {
            class: "AttributeError".into(),
            message: format!("'{class}' object has no attribute 'windows'"),
        }),
    }
}

/// `sequence.add_window(window)`: `windows.append(window)`, unvalidated.
///
/// # Errors
///
/// That `windows` is missing or no list (the `AttributeError` of `append` on a tuple).
pub fn add_window(instance: &mut Value, window: Value) -> Result<(), PyErrorValue> {
    windows_mut(instance, "append")?.push(window);
    Ok(())
}

/// `sequence.remove_window(index)`: `windows.pop(index)`.
///
/// # Errors
///
/// The `IndexError`s of `pop`; that `windows` is missing or no list (the `AttributeError`
/// of `pop` on a non-empty tuple, before the index is checked).
pub fn remove_window(instance: &mut Value, index: i64) -> Result<Value, PyErrorValue> {
    let place = {
        let Value::Model(model) = &*instance else {
            return Err(no_attribute(instance, "remove_window"));
        };
        let fields = SequenceFields::of(model)?;
        if is_tuple(instance) && !fields.items.is_empty() {
            return Err(tuple_lacks("pop"));
        }
        fields.remove_place(index)?
    };
    Ok(windows_mut(instance, "pop")?.remove(place))
}

/// `sequence.clear_windows()`.
///
/// # Errors
///
/// That `windows` is missing or no list (the `AttributeError` of `clear` on a tuple).
pub fn clear_windows(instance: &mut Value) -> Result<(), PyErrorValue> {
    windows_mut(instance, "clear")?.clear();
    Ok(())
}

/// `sequence.sort_windows_by_start_time(reference_date)`: a stable sort in place; an
/// error leaves the order as it is. An empty `windows` returns at once; a non-empty tuple
/// raises when `sort` is looked up, before any sort key runs.
///
/// # Errors
///
/// Those of [`SequenceFields::sort_order`]; the `AttributeError` of `sort` on a tuple.
pub fn sort_windows_by_start_time(
    instance: &mut Value,
    reference_date: Option<&DateTime>,
) -> Result<(), PyErrorValue> {
    let order = {
        let Value::Model(model) = &*instance else {
            return Err(no_attribute(instance, "sort_windows_by_start_time"));
        };
        let fields = SequenceFields::of(model)?;
        if is_tuple(instance) {
            return if fields.items.is_empty() {
                Ok(())
            } else {
                Err(tuple_lacks("sort"))
            };
        }
        fields.sort_order(reference_date)?
    };
    let items = windows_mut(instance, "sort")?;
    let mut slots: Vec<Option<Value>> = items.drain(..).map(Some).collect();
    items.extend(
        order
            .into_iter()
            .filter_map(|i| slots.get_mut(i).and_then(Option::take)),
    );
    Ok(())
}
