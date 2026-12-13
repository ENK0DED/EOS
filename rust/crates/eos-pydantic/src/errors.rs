//! `ValidationError` of pydantic-core 2.50.5: its line errors, messages, `errors()`, `str()`
//! and `json()` (`src/errors/`).

use std::fmt;

use crate::json::{JsonOut, NanMode, write_json};
use crate::value::{Dict, Int, PyErrorValue, Value};

/// The documentation page an error links to (`errors.pydantic.dev/2.14/v/<type>`).
const URL_PREFIX: &str = "https://errors.pydantic.dev/2.14/v/";

/// Whether the outer input was a Python object or JSON text: some messages differ
/// (`Input should be a valid dictionary` and `Input should be an object`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputType {
    /// `model_validate` and the validation of an assignment.
    #[default]
    Python,
    /// `model_validate_json`.
    Json,
}

/// An item of an error location: a field name, a key or an index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocItem {
    /// A string item.
    Str(String),
    /// An int item (a position, an int key).
    Int(i64),
}

impl LocItem {
    /// Returns the location item of a dict key or other object, as pydantic-core takes it
    /// (`LocItem::from(&PyAny)`): strings and ints as they are, everything else by its repr.
    #[must_use]
    pub fn from_value(value: &Value) -> Self {
        match value {
            Value::Str(text) => Self::Str(text.clone()),
            Value::Int(Int::Small(small)) => Self::Int(*small),
            Value::Bool(b) => Self::Int(i64::from(*b)),
            // `extract::<i64>()` takes a member of an int enum as its int.
            Value::Enum(member) if member.class.kind.is_int() => Self::from_value(member.value()),
            other => match other.as_str_like() {
                Some(text) => Self::Str(text.to_owned()),
                None => Self::Str(other.repr()),
            },
        }
    }

    fn to_value(&self) -> Value {
        match self {
            Self::Str(text) => Value::Str(text.clone()),
            Self::Int(int) => Value::from(*int),
        }
    }
}

impl From<&str> for LocItem {
    fn from(text: &str) -> Self {
        Self::Str(text.to_owned())
    }
}

impl From<usize> for LocItem {
    fn from(index: usize) -> Self {
        Self::Int(i64::try_from(index).unwrap_or(i64::MAX))
    }
}

impl fmt::Display for LocItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Str(text) if text.contains('.') => write!(f, "`{text}`"),
            Self::Str(text) => write!(f, "{text}"),
            Self::Int(int) => write!(f, "{int}"),
        }
    }
}

/// The kind of a line error: its type, message templates and context (`ErrorType`).
#[derive(Debug, Clone)]
pub struct ErrorKind {
    /// The error type (`int_parsing`).
    pub type_name: String,
    /// The message template for Python input.
    template_python: String,
    /// The message template for JSON input.
    template_json: String,
    /// The context: what the template refers to, in the order of `ctx`.
    pub ctx: Vec<(String, Value)>,
    /// Whether the error is a `PydanticCustomError` (no URL).
    pub custom: bool,
    /// Values the template uses but `ctx` does not show (`expected_plural`).
    hidden: Vec<(String, String)>,
}

/// Returns the message template of an error type of pydantic-core, for Python and JSON
/// input (`message_template_python` and `message_template_json` of `errors/types.rs`).
fn templates(type_name: &str) -> (&'static str, Option<&'static str>) {
    match type_name {
        "no_such_attribute" => ("Object has no attribute '{attribute}'", None),
        "json_invalid" => ("Invalid JSON: {error}", None),
        // The date and time types of pydantic-core.
        "date_type" => ("Input should be a valid date", None),
        "date_parsing" => (
            "Input should be a valid date in the format YYYY-MM-DD, {error}",
            None,
        ),
        "date_from_datetime_parsing" => ("Input should be a valid date or datetime, {error}", None),
        "date_from_datetime_inexact" => (
            "Datetimes provided to dates should have zero time - e.g. be exact dates",
            None,
        ),
        "date_past" => ("Date should be in the past", None),
        "date_future" => ("Date should be in the future", None),
        "time_type" => ("Input should be a valid time", None),
        "time_parsing" => ("Input should be in a valid time format, {error}", None),
        "datetime_type" => ("Input should be a valid datetime", None),
        "datetime_parsing" => ("Input should be a valid datetime, {error}", None),
        "datetime_object_invalid" => ("Invalid datetime object, got {error}", None),
        "datetime_from_date_parsing" => ("Input should be a valid datetime or date, {error}", None),
        "datetime_past" => ("Input should be in the past", None),
        "datetime_future" => ("Input should be in the future", None),
        "timezone_naive" => ("Input should not have timezone info", None),
        "timezone_aware" => ("Input should have timezone info", None),
        "timezone_offset" => (
            "Timezone offset of {tz_expected} required, got {tz_actual}",
            None,
        ),
        "time_delta_type" => (
            "Input should be a valid timedelta",
            Some("Input should be a valid duration"),
        ),
        "time_delta_parsing" => (
            "Input should be a valid timedelta, {error}",
            Some("Input should be a valid duration, {error}"),
        ),
        "json_type" => ("JSON input should be string, bytes or bytearray", None),
        "recursion_loop" => ("Recursion error - cyclic reference detected", None),
        "missing" => ("Field required", None),
        "frozen_field" => ("Field is frozen", None),
        "frozen_instance" => ("Instance is frozen", None),
        "extra_forbidden" => ("Extra inputs are not permitted", None),
        "invalid_key" => ("Keys should be strings", None),
        "model_type" => (
            "Input should be a valid dictionary or instance of {class_name}",
            Some("Input should be an object"),
        ),
        "model_attributes_type" => (
            "Input should be a valid dictionary or object to extract fields from",
            Some("Input should be an object"),
        ),
        "none_required" => ("Input should be None", Some("Input should be null")),
        "greater_than" => ("Input should be greater than {gt}", None),
        "greater_than_equal" => ("Input should be greater than or equal to {ge}", None),
        "less_than" => ("Input should be less than {lt}", None),
        "less_than_equal" => ("Input should be less than or equal to {le}", None),
        "multiple_of" => ("Input should be a multiple of {multiple_of}", None),
        "finite_number" => ("Input should be a finite number", None),
        "too_short" => (
            "{field_type} should have at least {min_length} item{expected_plural} after validation, not {actual_length}",
            None,
        ),
        "too_long" => (
            "{field_type} should have at most {max_length} item{expected_plural} after validation, not {actual_length}",
            None,
        ),
        "string_type" => ("Input should be a valid string", None),
        "string_unicode" => (
            "Input should be a valid string, unable to parse raw data as a unicode string",
            None,
        ),
        "string_too_short" => (
            "String should have at least {min_length} character{expected_plural}",
            None,
        ),
        "string_too_long" => (
            "String should have at most {max_length} character{expected_plural}",
            None,
        ),
        "string_pattern_mismatch" => ("String should match pattern '{pattern}'", None),
        "enum" => ("Input should be {expected}", None),
        "dict_type" => (
            "Input should be a valid dictionary",
            Some("Input should be an object"),
        ),
        "list_type" => (
            "Input should be a valid list",
            Some("Input should be a valid array"),
        ),
        "tuple_type" => (
            "Input should be a valid tuple",
            Some("Input should be a valid array"),
        ),
        "set_type" => (
            "Input should be a valid set",
            Some("Input should be a valid array"),
        ),
        "set_item_not_hashable" => ("Set items should be hashable", None),
        "frozen_set_type" => (
            "Input should be a valid frozenset",
            Some("Input should be a valid array"),
        ),
        "bool_type" => ("Input should be a valid boolean", None),
        "bool_parsing" => (
            "Input should be a valid boolean, unable to interpret input",
            None,
        ),
        "int_type" => ("Input should be a valid integer", None),
        "int_parsing" => (
            "Input should be a valid integer, unable to parse string as an integer",
            None,
        ),
        "int_from_float" => (
            "Input should be a valid integer, got a number with a fractional part",
            None,
        ),
        "int_parsing_size" => (
            "Unable to parse input string as an integer, exceeded maximum size",
            None,
        ),
        "float_type" => ("Input should be a valid number", None),
        "float_parsing" => (
            "Input should be a valid number, unable to parse string as a number",
            None,
        ),
        "bytes_type" => ("Input should be a valid bytes", None),
        "bytes_too_short" => (
            "Data should have at least {min_length} byte{expected_plural}",
            None,
        ),
        "bytes_too_long" => (
            "Data should have at most {max_length} byte{expected_plural}",
            None,
        ),
        "value_error" => ("Value error, {error}", None),
        "assertion_error" => ("Assertion failed, {error}", None),
        "literal_error" => ("Input should be {expected}", None),
        "is_instance_of" => ("Input should be an instance of {class}", None),
        "union_tag_invalid" => (
            "Input tag '{tag}' found using {discriminator} does not match any of the expected tags: {expected_tags}",
            None,
        ),
        "union_tag_not_found" => (
            "Unable to extract tag using discriminator {discriminator}",
            None,
        ),
        "uuid_type" => ("UUID input should be a string, bytes or UUID object", None),
        "uuid_parsing" => ("Input should be a valid UUID, {error}", None),
        _ => ("", None),
    }
}

/// Returns `"s"` unless the count is 1 (`plural_s`).
fn plural_s(count: &Value) -> String {
    if matches!(count, Value::Int(Int::Small(1))) {
        String::new()
    } else {
        "s".to_owned()
    }
}

/// The `TypeError` of `PydanticKnownError` for a context value that is no `Number`, which
/// names the variant of pydantic-core's `ErrorType` (`greater_than` is `GreaterThan`):
/// "GreaterThan: 'gt' context value must be a Number".
/// The class of [`not_ported`]: what pydantic accepts and the port refuses.
pub const NOT_PORTED: &str = "NotPortedError";

/// The error for an input pydantic takes and the port does not: class [`NOT_PORTED`],
/// message "not ported: {what}". No exception of Python has this class, so a caller tells
/// it apart from what Python itself raises.
#[must_use]
pub fn not_ported(what: &str) -> PyErrorValue {
    PyErrorValue {
        class: NOT_PORTED.to_owned(),
        message: format!("not ported: {what}"),
    }
}

fn not_a_number(type_name: &str, key: &str) -> PyErrorValue {
    let variant: String = type_name
        .split('_')
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().chain(chars).collect()
            })
        })
        .collect();
    PyErrorValue {
        class: "TypeError".into(),
        message: format!("{variant}: '{key}' context value must be a Number"),
    }
}

impl ErrorKind {
    /// Returns an error of a known type of pydantic-core with its context.
    #[must_use]
    pub fn new(type_name: &str, ctx: Vec<(&str, Value)>) -> Self {
        let (python, json) = templates(type_name);
        let ctx: Vec<(String, Value)> = ctx.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        let mut hidden = Vec::new();
        for key in ["min_length", "max_length"] {
            if let Some((_, count)) = ctx.iter().find(|(name, _)| name == key) {
                hidden.push(("expected_plural".to_owned(), plural_s(count)));
            }
        }
        // `too_long` of a set or a dict does not know the length of the input.
        if type_name == "too_long"
            && ctx
                .iter()
                .any(|(name, value)| name == "actual_length" && matches!(value, Value::None))
        {
            hidden.push(("actual_length".to_owned(), "more".to_owned()));
        }
        Self {
            type_name: type_name.to_owned(),
            template_python: python.to_owned(),
            template_json: json.unwrap_or(python).to_owned(),
            ctx,
            custom: false,
            hidden,
        }
    }

    /// `PydanticKnownError(type_name, {key: bound})` of a validator of `_validators.py`:
    /// the context's `Number` is the bound as an `i64` (a bool as 0 or 1), else as an `f64`
    /// (an int beyond `i64` shown with Rust's `{}`), else a str, a member of an int or str
    /// enum as its value; `ctx` keeps the bound.
    ///
    /// # Errors
    ///
    /// `TypeError` "GreaterThan: 'gt' context value must be a Number" (the variant of
    /// pydantic-core named) for a bound that is none of these (an int too large for a float);
    /// [`not_ported`] for an extension value, which pydantic-core takes where it is a
    /// `Number` (a `Decimal`).
    pub fn known_number(type_name: &str, key: &str, bound: Value) -> Result<Self, PyErrorValue> {
        // A member of an int or str enum is its int or str (`Number` extracts it), shown
        // by its value; `ctx` keeps the member.
        let number = match &bound {
            Value::Enum(member) if member.class.kind.is_int() || member.class.kind.is_str() => {
                member.value()
            }
            other => other,
        };
        let shown = match number {
            Value::Bool(b) => Some(i64::from(*b).to_string()),
            Value::Int(int) if int.as_i64().is_none() => match int.to_f64() {
                Some(float) if float.is_finite() => Some(format!("{float}")),
                _ => return Err(not_a_number(type_name, key)),
            },
            Value::Int(_) | Value::Float(_) | Value::Str(_) if matches!(bound, Value::Enum(_)) => {
                Some(number.str())
            }
            Value::Int(_) | Value::Float(_) | Value::Str(_) => None,
            Value::Ext(ext) => {
                return Err(not_ported(&format!(
                    "a {} as the context {key:?} of a known error",
                    ext.0.type_name()
                )));
            }
            _ => return Err(not_a_number(type_name, key)),
        };
        let mut kind = Self::new(type_name, vec![(key, bound)]);
        if let Some(text) = shown {
            kind.hidden.push((key.to_owned(), text));
        }
        Ok(kind)
    }

    /// Returns an error of a known type without context.
    #[must_use]
    pub fn simple(type_name: &str) -> Self {
        Self::new(type_name, Vec::new())
    }

    /// Returns a `PydanticCustomError` (`custom_error_type` of a union, `path_type`).
    #[must_use]
    pub fn custom(type_name: &str, message: &str) -> Self {
        Self {
            type_name: type_name.to_owned(),
            template_python: message.to_owned(),
            template_json: message.to_owned(),
            ctx: Vec::new(),
            custom: true,
            hidden: Vec::new(),
        }
    }

    /// Returns the message for input of the given type (`render_message`).
    #[must_use]
    pub fn message(&self, input_type: InputType) -> String {
        let template = match input_type {
            InputType::Python => &self.template_python,
            InputType::Json => &self.template_json,
        };
        let mut message = template.clone();
        for (key, text) in &self.hidden {
            message = message.replace(&format!("{{{key}}}"), text);
        }
        for (key, value) in &self.ctx {
            let text = match value {
                // Number of pydantic-core displays floats with Rust's `{}`.
                Value::Float(float) => format!("{float}"),
                other => other.str(),
            };
            message = message.replace(&format!("{{{key}}}"), &text);
        }
        message
    }
}

/// One error of a validation: kind, location (outermost first) and input.
#[derive(Debug, Clone)]
pub struct LineError {
    /// The kind of error.
    pub kind: ErrorKind,
    /// The location, outermost item first.
    pub loc: Vec<LocItem>,
    /// The input that failed.
    pub input: Value,
}

impl LineError {
    /// Returns an error at the empty location.
    #[must_use]
    pub fn new(kind: ErrorKind, input: Value) -> Self {
        Self {
            kind,
            loc: Vec::new(),
            input,
        }
    }

    /// Returns the error with an item put in front of its location (`with_outer_location`).
    #[must_use]
    pub fn with_outer(mut self, item: LocItem) -> Self {
        self.loc.insert(0, item);
        self
    }

    fn url(&self) -> String {
        format!("{URL_PREFIX}{}", self.kind.type_name)
    }

    /// Returns the entry of `errors()`: `type`, `loc`, `msg`, `input`, `ctx` and `url`.
    #[must_use]
    pub fn as_dict(&self, input_type: InputType) -> Value {
        self.as_dict_with(input_type, ErrorsOptions::default())
    }

    /// Returns the entry of `errors(include_url=..., include_context=..., include_input=...)`.
    #[must_use]
    pub fn as_dict_with(&self, input_type: InputType, options: ErrorsOptions) -> Value {
        let mut dict = Dict::new();
        dict.insert("type".into(), Value::Str(self.kind.type_name.clone()));
        dict.insert(
            "loc".into(),
            Value::Tuple(self.loc.iter().map(LocItem::to_value).collect()),
        );
        dict.insert("msg".into(), Value::Str(self.kind.message(input_type)));
        if options.include_input {
            dict.insert("input".into(), self.input.clone());
        }
        if options.include_context && !self.kind.ctx.is_empty() {
            dict.insert(
                "ctx".into(),
                Value::Dict(Dict::from_str_pairs(self.kind.ctx.clone())),
            );
        }
        if options.include_url && !self.kind.custom {
            dict.insert("url".into(), Value::Str(self.url()));
        }
        Value::Dict(dict)
    }

    /// Returns the lines of the error in `str(ValidationError)` (`PyLineError::pretty`).
    fn pretty(&self, input_type: InputType) -> String {
        let mut output = String::new();
        if !self.loc.is_empty() {
            let items: Vec<String> = self.loc.iter().map(ToString::to_string).collect();
            output.push_str(&items.join("."));
            output.push('\n');
        }
        output.push_str(&format!(
            "  {} [type={}, input_value=",
            self.kind.message(input_type),
            self.kind.type_name
        ));
        output.push_str(&truncate(&self.input.repr(), 50));
        output.push_str(&format!(", input_type={}]", self.input.type_qualname()));
        if !self.kind.custom {
            output.push_str(&format!(
                "\n    For further information visit {}",
                self.url()
            ));
        }
        output
    }
}

/// Returns a string cut in the middle to at most about `max_len` bytes, at char boundaries
/// (`write_truncated_to_limited_bytes`).
#[must_use]
pub fn truncate(text: &str, max_len: usize) -> String {
    if text.len() <= max_len {
        return text.to_owned();
    }
    let mid = max_len.div_ceil(2);
    let mut start_end = mid;
    while !text.is_char_boundary(start_end) {
        start_end -= 1;
    }
    let mut tail_start = text.len() - mid.saturating_sub(1);
    while !text.is_char_boundary(tail_start) {
        tail_start += 1;
    }
    format!("{}...{}", &text[..start_end], &text[tail_start..])
}

/// The keywords of `ValidationError.errors()`: each true by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ErrorsOptions {
    /// `include_url`.
    pub include_url: bool,
    /// `include_context`.
    pub include_context: bool,
    /// `include_input`.
    pub include_input: bool,
}

impl std::default::Default for ErrorsOptions {
    fn default() -> Self {
        Self {
            include_url: true,
            include_context: true,
            include_input: true,
        }
    }
}

/// A `pydantic_core.ValidationError`.
#[derive(Debug, Clone)]
pub struct ValidationError {
    /// The title: the model's name.
    pub title: String,
    /// Whether the input was Python or JSON.
    pub input_type: InputType,
    /// The line errors in order.
    pub errors: Vec<LineError>,
}

impl ValidationError {
    /// Returns `error_count()`.
    #[must_use]
    pub fn error_count(&self) -> usize {
        self.errors.len()
    }

    /// Returns `errors()`: a list of dicts.
    #[must_use]
    pub fn errors(&self) -> Value {
        self.errors_with(ErrorsOptions::default())
    }

    /// Returns `errors(include_url=..., include_context=..., include_input=...)`.
    #[must_use]
    pub fn errors_with(&self, options: ErrorsOptions) -> Value {
        Value::List(
            self.errors
                .iter()
                .map(|e| e.as_dict_with(self.input_type, options))
                .collect(),
        )
    }

    /// Returns `json()`: the entries of `errors()` as JSON, the inputs by pydantic's inference
    /// serializer, NaN and infinities as JavaScript constants and `ctx` values as strings
    /// where JSON has no form for them.
    ///
    /// # Errors
    ///
    /// `ValueError` for an input that holds bytes that are not UTF-8.
    pub fn json(&self) -> Result<String, JsonError> {
        let entries = self
            .errors
            .iter()
            .map(|error| -> Result<JsonOut, JsonError> {
                let mut object: Vec<(String, JsonOut)> = vec![
                    ("type".into(), JsonOut::Str(error.kind.type_name.clone())),
                    (
                        "loc".into(),
                        JsonOut::Array(
                            error
                                .loc
                                .iter()
                                .map(|item| match item {
                                    LocItem::Str(text) => JsonOut::Str(text.clone()),
                                    LocItem::Int(int) => JsonOut::Int(Int::Small(*int)),
                                })
                                .collect(),
                        ),
                    ),
                    (
                        "msg".into(),
                        JsonOut::Str(error.kind.message(self.input_type)),
                    ),
                    (
                        "input".into(),
                        crate::serialize::infer_json(&error.input).map_err(json_error)?,
                    ),
                ];
                if !error.kind.ctx.is_empty() {
                    object.push((
                        "ctx".into(),
                        JsonOut::Object(
                            error
                                .kind
                                .ctx
                                .iter()
                                .map(|(key, value)| {
                                    let out = match value {
                                        Value::Exception(exception) => {
                                            JsonOut::Str(exception.message.clone())
                                        }
                                        other => crate::serialize::infer_json(other)
                                            .map_err(json_error)?,
                                    };
                                    Ok((key.clone(), out))
                                })
                                .collect::<Result<_, JsonError>>()?,
                        ),
                    ));
                }
                // `json()` writes the URL of a custom error too, `errors()` and `str()` do not.
                object.push(("url".into(), JsonOut::Str(error.url())));
                Ok(JsonOut::Object(object))
            })
            .collect::<Result<_, JsonError>>()?;
        Ok(write_json(
            &JsonOut::Array(entries),
            None,
            NanMode::Constants,
        ))
    }
}

impl fmt::Display for ValidationError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let count = self.errors.len();
        let plural = if count == 1 { "" } else { "s" };
        let lines: Vec<String> = self
            .errors
            .iter()
            .map(|error| error.pretty(self.input_type))
            .collect();
        write!(
            f,
            "{count} validation error{plural} for {}\n{}",
            self.title,
            lines.join("\n")
        )
    }
}

impl std::error::Error for ValidationError {}

impl eos_numeric::PyException for ValidationError {
    fn class_name(&self) -> &'static str {
        "ValidationError"
    }
}

/// The `ValueError` of `ValidationError.json()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JsonError {
    /// The message.
    pub message: String,
}

impl fmt::Display for JsonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for JsonError {}

impl eos_numeric::PyException for JsonError {
    fn class_name(&self) -> &'static str {
        "ValueError"
    }
}

/// `json_py_err`: the message of a serialization error in `json()`.
fn json_error(error: crate::serialize::SerializationError) -> JsonError {
    let detail = error
        .message
        .strip_prefix("Error serializing to JSON: ")
        .unwrap_or(&error.message)
        .to_owned();
    JsonError {
        message: format!("Error serializing ValidationError to JSON: {detail}"),
    }
}

/// What a validator returns instead of a value (`ValError`).
#[derive(Debug, Clone)]
pub enum ValError {
    /// Line errors: the input is invalid.
    Lines(Vec<LineError>),
    /// An exception other than `ValueError`, `AssertionError` and `ValidationError` that a
    /// validator function raised: it propagates out of the validation.
    Raised(PyErrorValue),
}

impl ValError {
    /// Returns one line error at the empty location.
    #[must_use]
    pub fn new(kind: ErrorKind, input: Value) -> Self {
        Self::Lines(vec![LineError::new(kind, input)])
    }

    /// Returns the error with an item put in front of the location of each line error.
    #[must_use]
    pub fn with_outer(self, item: &LocItem) -> Self {
        match self {
            Self::Lines(lines) => Self::Lines(
                lines
                    .into_iter()
                    .map(|line| line.with_outer(item.clone()))
                    .collect(),
            ),
            raised @ Self::Raised(_) => raised,
        }
    }
}

/// The result of a validator.
pub type ValResult<T> = Result<T, ValError>;
