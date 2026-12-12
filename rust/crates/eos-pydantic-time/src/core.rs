//! pydantic-core 2.50.5's `datetime_schema()` (`validators/datetime.rs` with
//! `validate_datetime` and `validate_date` of `input/input_python.rs` and
//! `input/input_json.rs`, and the helpers of `input/datetime.rs`), with the option
//! `tz_constraint='aware'` that `pydantic.AwareDatetime` sets.
//!
//! A parsed value becomes a `datetime.datetime` with the zone `pydantic_core.TzInfo` of its
//! offset ([`eos_time::tz::core_tz`]); a value without offset stays naive.

use eos_pydantic::errors::{ErrorKind, ValError, ValResult};
use eos_pydantic::json::JsonValue;
use eos_pydantic::validate::{CustomValidator, Exactness, Input, State};
use eos_pydantic::value::{EnumKind, Int, Value};
use eos_time::datetime::{DateTime, DtClass, Naive};
use eos_time::tz;

use crate::objects::{self, as_date, as_datetime, as_speedate, from_datetime};
use crate::speedate;

/// An error of a known type of pydantic-core whose template `eos-pydantic` does not list
/// (`errors/types.rs`): the template is given here.
pub(crate) fn known(type_name: &str, template: &str, ctx: Vec<(&str, Value)>) -> ErrorKind {
    let mut kind = ErrorKind::custom(type_name, template);
    kind.custom = false;
    kind.ctx = ctx.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
    kind
}

fn datetime_type() -> ErrorKind {
    known(
        "datetime_type",
        "Input should be a valid datetime",
        Vec::new(),
    )
}

fn datetime_parsing(error: &str) -> ErrorKind {
    known(
        "datetime_parsing",
        "Input should be a valid datetime, {error}",
        vec![("error", Value::Str(error.to_owned()))],
    )
}

fn date_parsing(error: &str) -> ErrorKind {
    known(
        "date_parsing",
        "Input should be a valid date in the format YYYY-MM-DD, {error}",
        vec![("error", Value::Str(error.to_owned()))],
    )
}

fn datetime_from_date_parsing(error: Value) -> ErrorKind {
    known(
        "datetime_from_date_parsing",
        "Input should be a valid datetime or date, {error}",
        vec![("error", error)],
    )
}

/// `EitherDateTime`: a parsed value or a date-time object of the input.
enum Either {
    Raw(speedate::DateTime),
    Py(DateTime),
}

/// `ValidationMatch`: the value and how exactly it matched.
type Match = (Either, Exactness);

/// The text a str-like Python input holds (`cast::<PyString>` accepts a str enum member).
fn py_text(value: &Value) -> Option<&[u8]> {
    match value {
        Value::Bytes(bytes) => Some(bytes),
        other => other.as_str_like().map(str::as_bytes),
    }
}

fn parse_error(input: &Input<'_>, error: speedate::ParseError) -> ValError {
    ValError::new(datetime_parsing(error.message()), input.to_value())
}

/// `bytes_as_datetime`.
fn bytes_as_datetime(input: &Input<'_>, bytes: &[u8]) -> ValResult<Either> {
    speedate::DateTime::parse_bytes(bytes)
        .map(Either::Raw)
        .map_err(|e| parse_error(input, e))
}

/// `int_as_datetime`.
fn int_as_datetime(input: &Input<'_>, timestamp: i64) -> ValResult<Either> {
    speedate::DateTime::from_timestamp(timestamp, 0)
        .map(Either::Raw)
        .map_err(|e| parse_error(input, e))
}

/// `float_as_datetime`: `NaN values not permitted` first.
fn float_as_datetime(input: &Input<'_>, timestamp: f64) -> ValResult<Either> {
    if timestamp.is_nan() {
        return Err(ValError::new(
            datetime_parsing("NaN values not permitted"),
            input.to_value(),
        ));
    }
    speedate::DateTime::from_float(timestamp)
        .map(Either::Raw)
        .map_err(|e| parse_error(input, e))
}

/// `Input::validate_datetime` of a Python object and of JSON.
fn validate_datetime(input: &Input<'_>, strict: bool) -> ValResult<Match> {
    match input {
        Input::Py(value) => {
            if let Some(dt) = as_datetime(value) {
                let exactness = if dt.class == DtClass::Stdlib {
                    Exactness::Exact
                } else {
                    Exactness::Strict
                };
                return Ok((Either::Py(dt.clone()), exactness));
            }
            if !strict {
                let lax = |either: ValResult<Either>| either.map(|e| (e, Exactness::Lax));
                if let Some(bytes) = py_text(value) {
                    return lax(bytes_as_datetime(input, bytes));
                }
                // `extract_i64` and `extract::<f64>` read an `int` subclass, so the member
                // of an enum with `int` mixed in counts as its value (a plain enum does not).
                let number = match value {
                    Value::Enum(member) if member.class.kind == EnumKind::IntMixin => {
                        member.value()
                    }
                    other => other,
                };
                match number {
                    Value::Bool(_) => {}
                    Value::Int(Int::Small(int)) => return lax(int_as_datetime(input, *int)),
                    // `extract::<i64>` fails, `extract::<f64>` is `float(int)`: an
                    // `OverflowError` beyond the largest float, which ends the lax branch.
                    Value::Int(big) => {
                        if let Some(float) = big.to_f64() {
                            return lax(float_as_datetime(input, float));
                        }
                    }
                    Value::Float(float) => return lax(float_as_datetime(input, *float)),
                    _ => {
                        if let Some(date) = as_date(value) {
                            return lax(Ok(Either::Py(objects::midnight(date))));
                        }
                    }
                }
            }
            Err(ValError::new(datetime_type(), input.to_value()))
        }
        Input::Json(json) => match json {
            JsonValue::Str(text) => {
                bytes_as_datetime(input, text.as_bytes()).map(|e| (e, Exactness::Strict))
            }
            JsonValue::Int(Int::Small(int)) if !strict => {
                int_as_datetime(input, *int).map(|e| (e, Exactness::Lax))
            }
            JsonValue::Float(float) if !strict => {
                float_as_datetime(input, *float).map(|e| (e, Exactness::Lax))
            }
            _ => Err(ValError::new(datetime_type(), input.to_value())),
        },
        Input::Key(text) => bytes_as_datetime(input, text.as_bytes()).map(|e| (e, Exactness::Lax)),
    }
}

/// `validate_date(strict=False)` as `datetime_from_date` calls it: the date, or the line
/// errors (`date_parsing` of text, `date_type` otherwise).
fn validate_date(input: &Input<'_>) -> Result<speedate::Date, Option<ValError>> {
    let text = match input {
        Input::Py(value) => {
            if as_datetime(value).is_some() {
                return Err(None);
            }
            if let Some(date) = as_date(value) {
                #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
                return Ok(speedate::Date {
                    year: date.year as u16,
                    month: date.month as u8,
                    day: date.day as u8,
                });
            }
            py_text(value)
        }
        Input::Json(JsonValue::Str(text)) => Some(text.as_bytes()),
        Input::Json(_) => None,
        Input::Key(text) => Some(text.as_bytes()),
    };
    let Some(bytes) = text else {
        return Err(None);
    };
    speedate::Date::parse_bytes(bytes)
        .map_err(|e| Some(ValError::new(date_parsing(e.message()), input.to_value())))
}

/// `datetime_from_date`: a date at midnight, naive; a `date_parsing` error becomes
/// `datetime_from_date_parsing`, any other error gives `None` (the error of the
/// date-time stands).
fn datetime_from_date(input: &Input<'_>) -> ValResult<Option<Either>> {
    match validate_date(input) {
        Ok(date) => Ok(Some(Either::Raw(speedate::DateTime {
            date,
            time: speedate::Time {
                hour: 0,
                minute: 0,
                second: 0,
                microsecond: 0,
                tz_offset: None,
            },
        }))),
        Err(Some(ValError::Lines(mut lines))) => {
            let mut parsing = false;
            for line in &mut lines {
                if line.kind.type_name == "date_parsing" {
                    let error = line
                        .kind
                        .ctx
                        .iter()
                        .find(|(k, _)| k == "error")
                        .map_or(Value::Str(String::new()), |(_, v)| v.clone());
                    line.kind = datetime_from_date_parsing(error);
                    parsing = true;
                }
            }
            if parsing {
                Err(ValError::Lines(lines))
            } else {
                Ok(None)
            }
        }
        Err(_) => Ok(None),
    }
}

/// `datetime_schema(tz_constraint=...)`: `aware` for `AwareDatetime`.
#[derive(Debug, Clone, Copy)]
pub struct DateTimeValidator {
    /// `tz_constraint='aware'`.
    pub aware: bool,
}

impl DateTimeValidator {
    /// `EitherDateTime::try_into_py`: a parsed value becomes a `datetime.datetime`.
    fn into_value(either: Either, input: &Input<'_>) -> ValResult<Value> {
        match either {
            Either::Py(dt) => Ok(from_datetime(dt)),
            Either::Raw(raw) => {
                if raw.date.year == 0 {
                    return Err(ValError::new(
                        datetime_parsing("year 0 is out of range"),
                        input.to_value(),
                    ));
                }
                let zone = match raw.time.tz_offset {
                    Some(seconds) => Some(tz::core_tz(seconds).map_err(|e| {
                        ValError::Raised(eos_pydantic::value::PyErrorValue {
                            class: "ValueError".into(),
                            message: e.message,
                        })
                    })?),
                    None => None,
                };
                let n = Naive {
                    year: i64::from(raw.date.year),
                    month: u32::from(raw.date.month),
                    day: u32::from(raw.date.day),
                    hour: u32::from(raw.time.hour),
                    minute: u32::from(raw.time.minute),
                    second: u32::from(raw.time.second),
                    microsecond: raw.time.microsecond,
                };
                Ok(from_datetime(DateTime::new(n, 0, zone, DtClass::Stdlib)))
            }
        }
    }
}

impl CustomValidator for DateTimeValidator {
    fn name(&self) -> String {
        "datetime".into()
    }

    fn validate(&self, input: Input<'_>, state: &mut State) -> ValResult<Value> {
        let strict = state.strict_or(false);
        let either = match validate_datetime(&input, strict) {
            Ok((either, exactness)) => {
                state.floor_exactness(exactness);
                either
            }
            Err(lines @ ValError::Lines(_)) if !strict => {
                state.floor_exactness(Exactness::Lax);
                datetime_from_date(&input)?.ok_or(lines)?
            }
            Err(other) => return Err(other),
        };
        if self.aware {
            let offset = match &either {
                Either::Raw(raw) => raw.time.tz_offset,
                Either::Py(dt) => match as_speedate(dt) {
                    Some(raw) => raw.time.tz_offset,
                    None => {
                        let error = dt.utcoffset().err().map_or(String::new(), |e| e.message);
                        return Err(ValError::new(
                            known(
                                "datetime_object_invalid",
                                "Invalid datetime object, got {error}",
                                vec![("error", Value::Str(error))],
                            ),
                            input.to_value(),
                        ));
                    }
                },
            };
            if offset.is_none() {
                return Err(ValError::new(
                    known(
                        "timezone_aware",
                        "Input should have timezone info",
                        Vec::new(),
                    ),
                    input.to_value(),
                ));
            }
        }
        Self::into_value(either, &input)
    }
}
