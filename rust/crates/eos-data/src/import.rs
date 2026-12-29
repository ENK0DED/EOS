//! `DataImportMixin` of `core/dataabc.py` and the import models `PydanticDateTimeData` and
//! `PydanticDateTimeDataFrame` of `core/pydantic.py`.
//!
//! The import methods are methods of [`DataSequence`]; the input Python reads from the
//! energy management (`ems_start_datetime`) is a field of [`ImportOptions`]. The two
//! models are model classes of `eos-pydantic` ([`datetime_data_model`],
//! [`datetime_dataframe_model`]), so validation errors are pydantic's. A data frame is the
//! [`Frame`] that `PydanticDateTimeDataFrame.to_dataframe()` builds; it is the only data
//! frame the callers pass to `import_from_dataframe` (see `rust/PORTING.md`).

use std::cell::RefCell;
use std::sync::{Arc, OnceLock};

use eos_core::pathlib::{Fs, PyPath};
use eos_coremodel::pydantic::pydantic_base_model;
use eos_coremodel::pyjson;
use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::schema::{
    Field, FieldValidatorFn, ModelBuilder, ModelClass, ModelValidatorFn, Type,
};
use eos_pydantic::validate::{FnError, Info};
use eos_pydantic::value::{Dict, PyErrorValue, Value, py_set};
use eos_pydantic_time::objects::{as_datetime, from_datetime, from_duration};
use eos_pydantic_time::value::{fn_error, to_input};
use eos_pydantic_time::zones::zoneinfo_key_validator;
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, to_datetime, to_duration};
use eos_time::duration::Duration;
use eos_time::error::PyError;
use eos_time::pystr;

use crate::error::{DataError, Result};
use crate::record::DATE_TIME;
use crate::sequence::DataSequence;
use crate::series::Column;
use crate::timestamp::{DbTimestamp, generate_timestamps, instant_us};

/// The module of the import models.
const PYDANTIC_MODULE: &str = "akkudoktoreos.core.pydantic";

/// The message of `validate_data` for data that are no dict of dicts.
const NOT_A_FRAME: &str = "Data values must be dicts (DataFrame format), not scalars. Use \
                           DateTimeData or DateTimeSeries format instead.";

/// The deepest nesting of lists [`DataSequence::import_from_dict`] looks into for
/// `pd.isna` (numpy allows 64 dimensions).
const ISNA_DEPTH_LIMIT: usize = 32;

/// The arguments of the import methods besides the data: `key_prefix`, `start_datetime`
/// and `interval`, and `ems_start_datetime` (`get_ems().start_datetime`), which Python
/// reads from the energy management.
#[derive(Clone, Debug, Default)]
pub struct ImportOptions {
    /// `key_prefix`: only keys that start with it are imported.
    pub key_prefix: String,
    /// `start_datetime`: the date-time of the first value of a dict import.
    pub start_datetime: Option<DateTime>,
    /// `interval`: the step between the values of a dict import (one hour if `None`).
    pub interval: Option<Duration>,
    /// `ems_start_datetime`: the start of the energy management, the default start.
    pub ems_start: Option<DateTime>,
    /// Whether imported values remove the stored ones they cover, as those of a
    /// `PredictionImportProvider` do.
    pub replace_covered: bool,
}

impl ImportOptions {
    /// The options a call without `key_prefix`, `start_datetime` and `interval` gets.
    #[must_use]
    pub fn defaults(&self) -> Self {
        Self {
            ems_start: self.ems_start.clone(),
            replace_covered: self.replace_covered,
            ..Self::default()
        }
    }
}

/// A `pandas.DataFrame` as `PydanticDateTimeDataFrame.to_dataframe()` builds it: the index
/// and the columns in their order, each with the dtype pandas infers.
#[derive(Clone, Debug)]
pub struct Frame {
    /// The index: date-times (a `DatetimeIndex`), or `None` for the empty index of a frame
    /// without rows (an `Index` of dtype `object`).
    pub index: Option<Vec<DateTime>>,
    /// The columns.
    pub columns: Vec<FrameColumn>,
}

/// A column of a [`Frame`].
#[derive(Clone, Debug)]
pub struct FrameColumn {
    /// The name.
    pub name: String,
    /// The values (`tolist()`): date-times of a `datetime64` column are date-time values,
    /// `NaT` is `None`.
    pub values: Column,
    /// Whether the dtype is `datetime64` (the `date_time` column made from the index, one of
    /// `datetime_columns`, a column of a `datetime64` dtype).
    pub datetime: bool,
}

// ------------------------------------------------------------------ python helpers

fn type_name(value: &Value) -> String {
    value.type_name()
}

/// `bool(value)` for the values of JSON and of the frames.
fn truthy(value: &Value) -> bool {
    match value {
        Value::None => false,
        Value::Bool(b) => *b,
        Value::Int(i) => !i.is_zero(),
        Value::Float(f) => *f != 0.0,
        Value::Str(s) => !s.is_empty(),
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            !items.is_empty()
        }
        Value::Dict(dict) => !dict.is_empty(),
        _ => true,
    }
}

/// `str(exception)` of an `eos-time` error.
fn py_str(error: &PyError) -> String {
    DataError::from(error.clone()).py_str()
}

fn value_or_type_error(error: &PyError) -> bool {
    error.is_value_error() || error.kind.name() == "TypeError"
}

thread_local! {
    static NAIVE_INPUT_TIMEZONE: RefCell<Option<String>> = const { RefCell::new(None) };
}

/// Runs `f` with `naive_input_timezone` set: the models of `core/pydantic.py` read times
/// without an offset as local times of `zone`, else of the host.
pub fn with_naive_input_timezone<T>(zone: &str, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<String>);
    impl Drop for Restore {
        fn drop(&mut self) {
            NAIVE_INPUT_TIMEZONE.with(|zone| *zone.borrow_mut() = self.0.take());
        }
    }
    let _restore = Restore(NAIVE_INPUT_TIMEZONE.with(|slot| slot.replace(Some(zone.to_owned()))));
    f()
}

/// `naive_input_timezone.get()`: the zone of times without an offset in validated input,
/// `None` for the one of the host.
#[must_use]
pub fn naive_input_timezone() -> Option<String> {
    NAIVE_INPUT_TIMEZONE.with(|zone| zone.borrow().clone())
}

/// `to_datetime(value, in_timezone=zone)`.
fn datetime_in(value: &Value, zone: Option<&str>) -> std::result::Result<DateTime, PyError> {
    let input = to_input(value)
        .ok_or_else(|| PyError::value(format!("Unsupported date input type: {}", value.repr())))?;
    let zone = zone.map_or(Input::None, |zone| Input::Str(zone.to_owned()));
    match to_datetime(&input, &Input::None, &zone, false, false)? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(_) => Err(PyError::value("to_datetime returned text")),
    }
}

/// `to_datetime(dt, as_string=True, in_timezone=zone)`.
fn datetime_text(dt: &DateTime, zone: &str) -> std::result::Result<String, PyError> {
    match to_datetime(
        &Input::DateTime(dt.clone()),
        &Input::Bool(true),
        &Input::Str(zone.to_owned()),
        false,
        false,
    )? {
        Formatted::Text(text) => Ok(text),
        Formatted::Value(_) => Err(PyError::value("to_datetime returned a value")),
    }
}

/// `to_duration(value)`.
fn duration_of(value: &Value) -> std::result::Result<Duration, PyError> {
    let input = to_input(value)
        .ok_or_else(|| PyError::value(format!("Unsupported input type: {}", value.type_name())))?;
    match to_duration(&input, &Input::None)? {
        Formatted::Value(d) => Ok(d),
        Formatted::Text(_) => Err(PyError::value("to_duration returned text")),
    }
}

/// `f"{seconds:g}"`: six significant digits without trailing zeros.
fn seconds_text(seconds: f64) -> String {
    let text = format!("{seconds:.5e}");
    let (digits, exponent) = text.split_once('e').unwrap_or((&text, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let trim = |text: &str| -> String {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            text.to_owned()
        }
    };
    if (-4..6).contains(&exponent) {
        let decimals = usize::try_from(5 - exponent).unwrap_or(0);
        trim(&format!("{seconds:.decimals$}"))
    } else {
        let sign = if exponent < 0 { '-' } else { '+' };
        format!("{}e{sign}{:02}", trim(digits), exponent.abs())
    }
}

/// The truth value of `value is not None and not pd.isna(value)`: whether an import
/// stores the value. `pd.isna` of a list is an object array of the shape numpy finds;
/// `not` of it raises unless it holds exactly one element.
///
/// # Errors
///
/// The `ValueError` of numpy for an array of no or several elements; `NotSupported` for
/// lists nested deeper than [`ISNA_DEPTH_LIMIT`].
fn is_stored(value: &Value) -> Result<bool> {
    match value {
        Value::None => Ok(false),
        Value::Float(f) => Ok(!f.is_nan()),
        Value::List(items) | Value::Tuple(items) => {
            let mut level: Vec<&Value> = items.iter().collect();
            let mut size: usize = items.len();
            let mut depth = 1;
            loop {
                if level.is_empty() {
                    break;
                }
                let mut length = None;
                let mut nested = true;
                for item in &level {
                    match item {
                        Value::List(inner) | Value::Tuple(inner) => match length {
                            None => length = Some(inner.len()),
                            Some(l) if l == inner.len() => {}
                            Some(_) => {
                                nested = false;
                                break;
                            }
                        },
                        _ => {
                            nested = false;
                            break;
                        }
                    }
                }
                let Some(length) = length.filter(|_| nested) else {
                    break;
                };
                depth += 1;
                if depth > ISNA_DEPTH_LIMIT {
                    return Err(DataError::not_supported(format!(
                        "pd.isna of lists nested deeper than {ISNA_DEPTH_LIMIT}"
                    )));
                }
                size = size.saturating_mul(length);
                level = level
                    .iter()
                    .flat_map(|item| match item {
                        Value::List(inner) | Value::Tuple(inner) => inner.iter().collect(),
                        _ => Vec::new(),
                    })
                    .collect();
            }
            match size {
                0 => Err(DataError::value(
                    "The truth value of an empty array is ambiguous. Use `array.size > 0` to \
                     check that an array is not empty.",
                )),
                1 => Ok(level.first().is_some_and(|element| match element {
                    Value::None => false,
                    Value::Float(f) => !f.is_nan(),
                    _ => true,
                })),
                _ => Err(DataError::value(
                    "The truth value of an array with more than one element is ambiguous. Use \
                     a.any() or a.all()",
                )),
            }
        }
        _ => Ok(true),
    }
}

// ------------------------------------------------------------------ the models

/// `PydanticDateTimeData.validate_root`.
fn validate_root(value: &Value) -> std::result::Result<Value, FnError> {
    let Value::Dict(dict) = value else {
        return Ok(value.clone());
    };
    // A list with only None must not cost the values of the other lists.
    let mut lists = dict
        .iter()
        .filter_map(|(_, v)| match v {
            Value::List(items) => Some(items),
            _ => None,
        })
        .peekable();
    if lists.peek().is_some() && lists.flatten().all(|item| matches!(item, Value::None)) {
        return Err(FnError::Value(
            "Lists cannot contain only None values.".into(),
        ));
    }
    let mut lengths: Vec<usize> = Vec::new();
    for (_, v) in dict.iter() {
        if let Value::List(items) = v
            && !lengths.contains(&items.len())
        {
            lengths.push(items.len());
        }
    }
    if lengths.len() > 1 {
        return Err(FnError::Value(
            "All lists in the dictionary must have the same length.".into(),
        ));
    }
    let mut out = dict.clone();
    let start_key = Value::Str("start_datetime".into());
    if let Some(start) = dict.get(&start_key) {
        let dt = datetime_in(start, naive_input_timezone().as_deref()).map_err(|e| fn_error(&e))?;
        out.insert(start_key, from_datetime(dt));
    }
    let interval_key = Value::Str("interval".into());
    if let Some(interval) = dict.get(&interval_key) {
        let duration = duration_of(interval).map_err(|e| fn_error(&e))?;
        out.insert(interval_key, from_duration(duration));
    }
    Ok(Value::Dict(out))
}

/// `PydanticDateTimeData`: a root model of `dict[str, str | list[float | int | str |
/// None]]` whose validator converts `start_datetime` and `interval`.
#[must_use]
pub fn datetime_data_model() -> Arc<ModelClass> {
    static MODEL: OnceLock<Arc<ModelClass>> = OnceLock::new();
    MODEL
        .get_or_init(|| {
            let item = Type::Union(vec![Type::Float, Type::Int, Type::Str, Type::None]);
            let root = Type::Dict(
                Box::new(Type::Str),
                Box::new(Type::Union(vec![Type::Str, Type::List(Box::new(item))])),
            );
            ModelBuilder::root("PydanticDateTimeData", root, Field::required())
                .module(PYDANTIC_MODULE)
                .field_validator(
                    &["root"],
                    "validate_root",
                    FieldValidatorFn::After(Arc::new(|value, _| validate_root(value))),
                )
                .build()
        })
        .clone()
}

/// `_input_datetime_index_key(index, None)`: `to_datetime(to_datetime(index,
/// in_timezone=naive_input_timezone), as_string=True, in_timezone="UTC")`.
fn input_index_key(key: &Value, zone: Option<&str>) -> std::result::Result<String, PyError> {
    datetime_text(&datetime_in(key, zone)?, "UTC")
}

/// The key set of a row equals `columns` (`set(row.keys()) == columns`).
fn same_columns(row: &Dict, columns: &Dict) -> bool {
    row.len() == columns.len() && row.iter().all(|(k, _)| columns.get(k).is_some())
}

/// `PydanticDateTimeDataFrame.validate_data` (mode `before`).
fn validate_data(value: &Value) -> std::result::Result<Value, FnError> {
    if !truthy(value) {
        return Ok(value.clone());
    }
    let Value::Dict(rows) = value else {
        return Err(FnError::Value(NOT_A_FRAME.into()));
    };
    let Some((_, Value::Dict(columns))) = rows.iter().next() else {
        return Err(FnError::Value(NOT_A_FRAME.into()));
    };
    for (_, row) in rows.iter() {
        match row {
            Value::Dict(row) => {
                if !same_columns(row, columns) {
                    return Err(FnError::Value("All rows must have the same columns".into()));
                }
            }
            other => {
                return Err(FnError::Other(PyErrorValue {
                    class: "AttributeError".into(),
                    message: format!("'{}' object has no attribute 'keys'", type_name(other)),
                }));
            }
        }
    }
    let mut out = Dict::new();
    let zone = naive_input_timezone();
    for (key, row) in rows.iter() {
        match input_index_key(key, zone.as_deref()) {
            Ok(text) => out.insert(Value::Str(text), row.clone()),
            Err(e) if value_or_type_error(&e) => {
                return Err(FnError::Value(format!(
                    "Invalid datetime string in index: {}",
                    py_str(&e)
                )));
            }
            Err(e) => return Err(fn_error(&e)),
        }
    }
    Ok(Value::Dict(out))
}

/// Whether `PydanticDateTimeDataFrame.validate_dtypes` accepts a dtype.
fn is_valid_dtype(dtype: &str) -> bool {
    dtype.starts_with("datetime64[ns")
        || dtype.starts_with("datetime64[us")
        || matches!(dtype, "int64" | "float64" | "bool" | "object" | "string")
}

/// `PydanticDateTimeDataFrame.validate_dtypes` (mode `after`).
fn validate_dtypes(value: &Value, info: &Info) -> std::result::Result<Value, FnError> {
    let Value::Dict(dtypes) = value else {
        return Ok(value.clone());
    };
    if dtypes.is_empty() {
        return Ok(value.clone());
    }
    let invalid: Vec<Value> = dtypes
        .iter()
        .filter(|(_, dtype)| !dtype.as_str_like().is_some_and(is_valid_dtype))
        .map(|(_, dtype)| dtype.clone())
        .collect();
    if !invalid.is_empty() {
        let set = Value::Set(py_set(invalid));
        return Err(FnError::Value(format!(
            "Unsupported dtypes: {}",
            set.repr()
        )));
    }
    let data = info
        .data
        .as_ref()
        .and_then(|fields| fields.iter().find(|(name, _)| name == "data"))
        .map(|(_, data)| data);
    if let Some(Value::Dict(data)) = data
        && let Some((_, Value::Dict(columns))) = data.iter().next()
    {
        let keys = py_set(dtypes.iter().map(|(k, _)| k.clone()).collect());
        let column_count = py_set(columns.iter().map(|(k, _)| k.clone()).collect()).len();
        let missing: Vec<Value> = keys
            .iter()
            .filter(|k| columns.get(k).is_none())
            .cloned()
            .collect();
        if !missing.is_empty() {
            // `set_difference` copies the table and discards the members of the other set
            // when the set is more than four times larger, else it adds the rest anew.
            let missing = if keys.len() >> 2 > column_count {
                missing
            } else {
                py_set(missing)
            };
            return Err(FnError::Value(format!(
                "dtype columns must exist in data columns: {}",
                Value::Set(missing).repr()
            )));
        }
    }
    Ok(value.clone())
}

/// `PydanticDateTimeDataFrame.render_index_in_tz` (model validator, mode `after`).
fn render_index_in_tz(instance: &mut Value) -> std::result::Result<(), FnError> {
    let Value::Model(model) = instance else {
        return Ok(());
    };
    let zone = match model.get("tz") {
        Some(Value::Str(zone)) if !zone.is_empty() => zone.clone(),
        _ => "UTC".to_owned(),
    };
    let Some((_, Value::Dict(data))) = model.dict.iter_mut().find(|(name, _)| name == "data")
    else {
        return Ok(());
    };
    let mut rendered = Dict::new();
    for (key, row) in data.iter() {
        let dt = datetime_in(key, None).map_err(|e| fn_error(&e))?;
        let text = datetime_text(&dt, &zone).map_err(|e| fn_error(&e))?;
        rendered.insert(Value::Str(text), row.clone());
    }
    *data = rendered;
    Ok(())
}

/// `PydanticDateTimeDataFrame.convert_datetime_columns` (model validator, mode `after`): a
/// missing value becomes `None`.
fn convert_datetime_columns(instance: &mut Value) -> std::result::Result<(), FnError> {
    let Value::Model(model) = instance else {
        return Ok(());
    };
    let zone = match model.get("tz") {
        Some(Value::Str(zone)) if !zone.is_empty() => Some(zone.clone()),
        _ => naive_input_timezone(),
    };
    let columns = match model.get("datetime_columns") {
        Some(Value::List(columns)) => columns.clone(),
        _ => return Ok(()),
    };
    let Some((_, Value::Dict(data))) = model.dict.iter_mut().find(|(name, _)| name == "data")
    else {
        return Ok(());
    };
    let invalid =
        |message: String| FnError::Value(format!("Invalid datetime value in column: {message}"));
    let mut converted = Dict::new();
    for (key, row) in data.iter() {
        let mut row = row.clone();
        if let Value::Dict(row) = &mut row {
            for column in &columns {
                let Some(value) = row.get(column) else {
                    continue;
                };
                let new = if is_stored(value).map_err(|e| invalid(e.py_str()))? {
                    match datetime_in(value, zone.as_deref()) {
                        Ok(dt) => from_datetime(dt),
                        Err(e) if value_or_type_error(&e) => return Err(invalid(py_str(&e))),
                        Err(e) => return Err(fn_error(&e)),
                    }
                } else {
                    Value::None
                };
                row.insert(column.clone(), new);
            }
        }
        converted.insert(key.clone(), row);
    }
    *data = converted;
    Ok(())
}

/// `PydanticDateTimeDataFrame`: `data` (rows by date-time), `dtypes`, `tz` and
/// `datetime_columns`, with its validators.
#[must_use]
pub fn datetime_dataframe_model() -> Arc<ModelClass> {
    static MODEL: OnceLock<Arc<ModelClass>> = OnceLock::new();
    MODEL
        .get_or_init(|| {
            let str_dict = |v: Type| Type::Dict(Box::new(Type::Str), Box::new(v));
            let extra = |text: &str| {
                let mut d = Dict::new();
                d.insert(Value::Str("description".into()), Value::Str(text.into()));
                Value::Dict(d)
            };
            pydantic_base_model("PydanticDateTimeDataFrame")
                .module(PYDANTIC_MODULE)
                .field("data", str_dict(str_dict(Type::Any)), Field::required())
                .field(
                    "dtypes",
                    str_dict(Type::Str),
                    Field::factory("dict", || Value::Dict(Dict::new())),
                )
                .field(
                    "tz",
                    Type::Optional(Box::new(Type::Str)),
                    Field::default(Value::None)
                        .json_schema_extra(extra("Timezone for datetime values")),
                )
                .field(
                    "datetime_columns",
                    Type::List(Box::new(Type::Str)),
                    Field::factory("<lambda>", || {
                        Value::List(vec![Value::Str(DATE_TIME.into())])
                    })
                    .json_schema_extra(extra("Columns to be treated as datetime")),
                )
                .field_validator(&["tz"], "validate_timezone", zoneinfo_key_validator())
                .field_validator(
                    &["data"],
                    "validate_data",
                    FieldValidatorFn::Before(Arc::new(|value, _| validate_data(value))),
                )
                .model_validator(
                    "render_index_in_tz",
                    ModelValidatorFn::AfterInPlace(Arc::new(|instance, _| {
                        render_index_in_tz(instance)
                    })),
                )
                .model_validator(
                    "convert_datetime_columns",
                    ModelValidatorFn::AfterInPlace(Arc::new(|instance, _| {
                        convert_datetime_columns(instance)
                    })),
                )
                .field_validator(
                    &["dtypes"],
                    "validate_dtypes",
                    FieldValidatorFn::After(Arc::new(validate_dtypes)),
                )
                .build()
        })
        .clone()
}

/// `PydanticDateTimeData.to_dict()`: the root dict.
///
/// # Errors
///
/// `TypeError` for a value that is no instance of [`datetime_data_model`].
pub fn datetime_data_to_dict(instance: &Value) -> Result<Value> {
    match instance {
        Value::Model(model) if model.class.name == "PydanticDateTimeData" => {
            Ok(model.get("root").cloned().unwrap_or(Value::None))
        }
        _ => Err(DataError::type_error("not a PydanticDateTimeData")),
    }
}

/// The ISO 8601 shape `pd.to_datetime(column, utc=True)` is ported for:
/// `YYYY-MM-DDTHH:MM:SS`, an optional fraction of up to six digits and an optional `Z`
/// or `±HH:MM`. Returns whether the text has an offset, `None` for another shape.
fn iso_shape(text: &str) -> Option<(bool, usize)> {
    let bytes = text.as_bytes();
    let digit = |i: usize| bytes.get(i).is_some_and(u8::is_ascii_digit);
    let at = |i: usize, c: u8| bytes.get(i) == Some(&c);
    let head = [0, 1, 2, 3, 5, 6, 8, 9, 11, 12, 14, 15, 17, 18];
    if !head.iter().all(|&i| digit(i))
        || !at(4, b'-')
        || !at(7, b'-')
        || !at(10, b'T')
        || !at(13, b':')
        || !at(16, b':')
    {
        return None;
    }
    let mut i = 19;
    let mut fraction = 0;
    if at(i, b'.') {
        i += 1;
        while digit(i) {
            i += 1;
            fraction += 1;
        }
        if fraction == 0 || fraction > 6 {
            return None;
        }
    }
    let offset = match bytes.get(i) {
        None => false,
        Some(b'Z') if i + 1 == bytes.len() => true,
        Some(b'+' | b'-')
            if i + 6 == bytes.len() && digit(i + 1) && digit(i + 2) && at(i + 3, b':') =>
        {
            digit(i + 4) && digit(i + 5)
        }
        _ => return None,
    };
    if !offset && i != bytes.len() {
        return None;
    }
    Some((offset, fraction))
}

/// `pd.to_datetime(df[column], utc=True)` for the columns it is ported for: date-times
/// (converted to UTC), `None`/NaN (`NaT`, kept as `None`) and ISO 8601 texts of one shape
/// (see [`iso_shape`]); the texts are read with `to_datetime` and converted to UTC.
fn to_utc_column(column: &Column) -> Result<Column> {
    let unsupported = || {
        DataError::not_supported(
            "pd.to_datetime of a column that holds other values than date-times, None and \
             ISO 8601 texts of one shape",
        )
    };
    let mut shape: Option<(bool, usize)> = None;
    let mut out = Vec::with_capacity(column.len());
    for value in column.to_values() {
        let converted = match &value {
            Value::None => Value::None,
            Value::Float(f) if f.is_nan() => Value::None,
            Value::Str(text) => {
                let this = iso_shape(text).ok_or_else(unsupported)?;
                if shape.is_some_and(|s| s.0 != this.0) {
                    return Err(unsupported());
                }
                shape = Some(this);
                let dt = datetime_in(&value, None)?;
                let dt = if this.0 {
                    dt
                } else {
                    // A text without offset is UTC for pandas.
                    datetime_in(&Value::Str(format!("{text}+00:00")), None)?
                };
                from_datetime(dt.astimezone(&eos_time::tz::utc())?)
            }
            other => match as_datetime(other) {
                Some(dt) => from_datetime(dt.astimezone(&eos_time::tz::utc())?),
                None => return Err(unsupported()),
            },
        };
        out.push(converted);
    }
    Ok(Column::Object(out))
}

/// `df[column].astype(bool)`: the truth value of every value (NaN is true).
fn to_bool_column(column: &Column) -> Column {
    Column::Bool(
        column
            .to_values()
            .iter()
            .map(|value| match value {
                Value::Float(f) if f.is_nan() => true,
                other => truthy(other),
            })
            .collect(),
    )
}

/// `PydanticDateTimeDataFrame.to_dataframe()`.
///
/// # Errors
///
/// `TypeError` for a value that is no instance of [`datetime_dataframe_model`]; the
/// errors of `to_datetime`; `NotSupported` for a `datetime64` dtype of a column other
/// than `date_time` that holds values, and for values `pd.to_datetime` is not ported for.
pub fn to_dataframe(instance: &Value) -> Result<Frame> {
    frame_of(instance, true)
}

/// [`to_dataframe`] with `dtypes` set to `{}`: measurements are numbers, a dtype such as
/// `bool` would lose them.
///
/// # Errors
///
/// Those of [`to_dataframe`] that do not come from `dtypes`.
pub fn to_measurement_dataframe(instance: &Value) -> Result<Frame> {
    frame_of(instance, false)
}

fn frame_of(instance: &Value, with_dtypes: bool) -> Result<Frame> {
    let Value::Model(model) = instance else {
        return Err(DataError::type_error("not a PydanticDateTimeDataFrame"));
    };
    if model.class.name != "PydanticDateTimeDataFrame" {
        return Err(DataError::type_error("not a PydanticDateTimeDataFrame"));
    }
    let zone = match model.get("tz") {
        Some(Value::Str(zone)) => Input::Str(zone.clone()),
        _ => Input::None,
    };
    let empty = Dict::new();
    let data = match model.get("data") {
        Some(Value::Dict(data)) => data,
        _ => &empty,
    };
    // `DataFrame.from_dict(data, orient="index")`: the columns in the order they first
    // appear, a value per row (`None` where a row lacks the column).
    let mut names: Vec<Value> = Vec::new();
    for (_, row) in data.iter() {
        if let Value::Dict(row) = row {
            for (key, _) in row.iter() {
                if !names.iter().any(|n| eos_pydantic::value::py_eq(n, key)) {
                    names.push(key.clone());
                }
            }
        }
    }
    if data.len().saturating_mul(names.len().saturating_add(1)) > 2_000_000 {
        return Err(DataError::not_supported(
            "import frame exceeds two million cells",
        ));
    }
    let mut columns: Vec<FrameColumn> = Vec::new();
    for name in &names {
        let values: Vec<Value> = data
            .iter()
            .map(|(_, row)| match row {
                Value::Dict(row) => row.get(name).cloned().unwrap_or(Value::None),
                _ => Value::None,
            })
            .collect();
        let text = name
            .as_str_like()
            .map(str::to_owned)
            .ok_or_else(|| DataError::not_supported("a column name that is no str"))?;
        // pandas infers `datetime64` for the converted `datetime_columns`.
        let datetime = values.iter().any(|v| as_datetime(v).is_some())
            && values
                .iter()
                .all(|v| as_datetime(v).is_some() || matches!(v, Value::None));
        columns.push(FrameColumn {
            name: text,
            values: Column::infer(values),
            datetime,
        });
    }
    let index = if data.is_empty() {
        None
    } else {
        let mut index = Vec::with_capacity(data.len());
        for (key, _) in data.iter() {
            let input = to_input(key)
                .ok_or_else(|| DataError::not_supported("an index key that is no str"))?;
            match to_datetime(&input, &Input::None, &zone, false, false)? {
                Formatted::Value(dt) => index.push(dt),
                Formatted::Text(_) => return Err(DataError::runtime("to_datetime returned text")),
            }
        }
        Some(index)
    };
    if !columns.iter().any(|c| c.name == DATE_TIME) {
        let values = index
            .iter()
            .flatten()
            .map(|dt| from_datetime(dt.clone()))
            .collect();
        columns.push(FrameColumn {
            name: DATE_TIME.to_owned(),
            values: Column::Object(values),
            // `df.index = []` is an `Index` of dtype `object`.
            datetime: index.is_some(),
        });
    }
    if with_dtypes && let Some(Value::Dict(dtypes)) = model.get("dtypes") {
        for (name, dtype) in dtypes.iter() {
            let (Some(name), Some(dtype)) = (name.as_str_like(), dtype.as_str_like()) else {
                continue;
            };
            let is_datetime =
                dtype.starts_with("datetime64[ns") || dtype.starts_with("datetime64[us");
            if !is_datetime && dtype != "bool" {
                continue;
            }
            // `df[col]` of a column that is not there (dtypes of a frame without rows).
            let Some(slot) = columns.iter_mut().find(|c| c.name == name) else {
                return Err(DataError::key(name));
            };
            if is_datetime {
                let all_missing = slot.values.to_values().iter().all(|v| {
                    matches!(v, Value::None) || matches!(v, Value::Float(f) if f.is_nan())
                });
                if name != DATE_TIME && !all_missing {
                    return Err(DataError::not_supported(
                        "a datetime64 dtype of a column other than date_time",
                    ));
                }
                slot.values = to_utc_column(&slot.values)?;
                slot.datetime = true;
            } else {
                slot.values = to_bool_column(&slot.values);
                slot.datetime = false;
            }
        }
    }
    Ok(Frame { index, columns })
}

// ------------------------------------------------------------------ the imports

/// `key in data` of a JSON value, as Python evaluates it.
///
/// # Errors
///
/// `TypeError` for a value that is no container.
fn contains(data: &Value, key: &str) -> Result<bool> {
    Ok(match data {
        Value::Dict(dict) => dict.get(&Value::Str(key.to_owned())).is_some(),
        Value::List(items) | Value::Tuple(items) => items
            .iter()
            .any(|item| matches!(item, Value::Str(s) if s == key)),
        Value::Str(text) => text.contains(key),
        other => {
            return Err(DataError::type_error(format!(
                "argument of type '{}' is not iterable",
                type_name(other)
            )));
        }
    })
}

/// `data[key]` of a JSON value that [`contains`] the key.
///
/// # Errors
///
/// The `TypeError` of indexing a list or a str with a str.
fn getitem(data: &Value, key: &str) -> Result<Value> {
    match data {
        Value::Dict(dict) => dict
            .get(&Value::Str(key.to_owned()))
            .cloned()
            .ok_or_else(|| DataError::key(key)),
        Value::Str(_) => Err(DataError::type_error(
            "string indices must be integers, not 'str'",
        )),
        _ => Err(DataError::type_error(
            "list indices must be integers or slices, not str",
        )),
    }
}

/// `to_datetime(data[key])` or `to_duration(data[key])` inside the `try` of
/// `_import_from_dict`: a `ValueError` or `TypeError` becomes `ValueError(f"Invalid {key}
/// in import data: {e}")`.
fn import_field<T>(
    data: &Value,
    key: &str,
    convert: impl Fn(&Value) -> std::result::Result<T, PyError>,
) -> Result<T> {
    let invalid = |message: String| {
        DataError::value(format!("Invalid {key} in import data: {message}"))
            .told_as(format!("Invalid {key} in import data"))
    };
    let value = getitem(data, key).map_err(|e| {
        if e.is_type_error() || e.is_value_error() {
            invalid(e.py_str())
        } else {
            e
        }
    })?;
    match convert(&value) {
        Ok(v) => Ok(v),
        Err(e) if value_or_type_error(&e) => Err(invalid(py_str(&e))),
        Err(e) => Err(e.into()),
    }
}

/// The imported values of the keys: each list belongs to the same date-times.
type ImportValues = Vec<(String, Vec<Value>)>;

/// Why imported data cannot be used, without them. Unlike in `foreign::reason` a `KeyError`
/// names a key of the data.
fn told_reason(error: &DataError) -> String {
    if error.is_type_error() {
        format!("{}: {}", error.class, error.py_str())
    } else {
        error.class.clone()
    }
}

fn processing_error(key: &str, error: DataError) -> DataError {
    if error.class == "NotSupported" {
        return error;
    }
    DataError::value(format!(
        "Error processing values for key '{key}': {}",
        error.py_str()
    ))
    .caused_by(&error)
    .told_as(format!(
        "Error processing values for key '{key}': {}",
        told_reason(&error)
    ))
}

impl DataSequence {
    /// `_import_timezone()`: the zone of imported times without an offset, that of the
    /// location, never the host's.
    #[must_use]
    pub fn import_timezone(&self) -> String {
        match &self.settings.timezone {
            Some(zone) if !zone.is_empty() => zone.clone(),
            _ => "UTC".to_owned(),
        }
    }

    /// `_raise_no_import_key(keys, key_prefix)`: reports data of which nothing can be
    /// imported; no error without keys.
    fn no_import_key(&self, mut keys: Vec<String>, key_prefix: &str) -> Result<()> {
        if keys.is_empty() {
            return Ok(());
        }
        keys.sort();
        let mut allowed = self.record_keys_writable();
        allowed.retain(|key| key.starts_with(key_prefix));
        allowed.sort();
        Err(DataError::value(format!(
            "No key of the import data can be imported: {}. Allowed keys: {}.",
            keys.join(", "),
            allowed.join(", ")
        ))
        .told_as(format!(
            "No key of the import data can be imported. Allowed keys: {}.",
            allowed.join(", ")
        )))
    }

    /// `_store_import_values(value_datetimes, import_values, interval)`: `None` and NaN keep
    /// the stored value. All values are checked first, so a rejected import leaves the
    /// stored values as they are.
    fn store_import_values(
        &mut self,
        datetimes: &[DateTime],
        mut values: ImportValues,
        interval: &Duration,
        replace_covered: bool,
    ) -> Result<()> {
        if self.text_is_no_value {
            self.convert_text(&mut values)?;
        }
        let mut updates = Vec::new();
        for (key, values) in values {
            let checked = datetimes
                .iter()
                .zip(values)
                .filter_map(|(dt, value)| match is_stored(&value) {
                    Ok(true) => Some(Ok((dt, value))),
                    Ok(false) => None,
                    Err(error) => Some(Err(error)),
                })
                .collect::<Result<Vec<_>>>()
                .and_then(|pairs| {
                    for (dt, value) in &pairs {
                        if key == DATE_TIME {
                            return Err(self.multiple_values(&key));
                        }
                        self.record_class().create(vec![
                            (DATE_TIME.to_owned(), from_datetime((*dt).clone())),
                            (key.clone(), value.clone()),
                        ])?;
                    }
                    Ok(pairs)
                })
                .map_err(|e| processing_error(&key, e))?;
            updates.push((key, checked));
        }
        for (key, pairs) in updates {
            let stored = (|| {
                if replace_covered {
                    let mut starts = pairs
                        .iter()
                        .map(|(dt, _)| instant_us(dt))
                        .collect::<Result<Vec<_>>>()?;
                    starts.sort_unstable();
                    self.drop_covered_values(&key, &starts, interval.total_seconds())?;
                }
                for (dt, value) in pairs {
                    self.update_value(dt, vec![(key.clone(), value)])?;
                }
                Ok(())
            })();
            stored.map_err(|e| processing_error(&key, e))?;
        }
        Ok(())
    }

    /// `import_from_dict(import_data, key_prefix, start_datetime, interval)`: the lists of
    /// the writable keys with the prefix, one value per `interval` from `start_datetime`
    /// (from the data, else the argument, else the start of the energy management); `None`
    /// and NaN are skipped.
    ///
    /// # Errors
    ///
    /// The exceptions of the reference with their messages: `ValueError` for a bad
    /// `start_datetime` or `interval`, data without an importable key, a value that is no
    /// list, lists of different lengths and values that fail (wrapped as `Error processing
    /// values for key ...`); `NotImplementedError` for an interval that is no positive
    /// number of whole seconds that divides an hour; `TypeError` and `AttributeError` for
    /// data that are no dict.
    pub fn import_from_dict(&mut self, data: &Value, options: &ImportOptions) -> Result<()> {
        let zone = self.import_timezone();
        let mut start = options.start_datetime.clone();
        if contains(data, "start_datetime")? {
            start = Some(import_field(data, "start_datetime", |value| {
                datetime_in(value, Some(&zone))
            })?);
        }
        if start.is_none() {
            start.clone_from(&options.ems_start);
        }
        let mut interval = options.interval.clone();
        if contains(data, "interval")? {
            interval = Some(import_field(data, "interval", duration_of)?);
        }
        let interval = match interval {
            Some(d) => d,
            None => duration_of(&Value::Str("1 hour".into()))?,
        };
        let total = interval.total_seconds();
        if total < 1.0 || total % 1.0 != 0.0 || 3600.0 % total != 0.0 {
            let text = format!(
                "Interval {} seconds does not fit into hour in whole seconds.",
                seconds_text(total)
            );
            eos_log::error!("core.dataabc", "{text}");
            return Err(DataError::not_implemented(text));
        }
        let Value::Dict(dict) = data else {
            return Err(DataError::new(
                "AttributeError",
                format!("'{}' object has no attribute 'keys'", type_name(data)),
            ));
        };
        let writable = self.record_keys_writable();
        let mut keys: Vec<(String, &Value)> = Vec::new();
        let mut names = Vec::new();
        for (key, value) in dict.iter() {
            let Some(name) = key.as_str_like() else {
                return Err(DataError::new(
                    "AttributeError",
                    format!("'{}' object has no attribute 'startswith'", type_name(key)),
                ));
            };
            if name == "start_datetime" || name == "interval" {
                continue;
            }
            names.push(name.to_owned());
            if name.starts_with(options.key_prefix.as_str()) && writable.iter().any(|w| w == name) {
                keys.push((name.to_owned(), value));
            }
        }
        if keys.is_empty() {
            return self.no_import_key(names, &options.key_prefix);
        }
        let mut lengths = Dict::new();
        let mut lists: ImportValues = Vec::new();
        for (key, value) in keys {
            let (Value::List(items) | Value::Tuple(items)) = value else {
                let text = format!("Value for key '{key}' must be a list, tuple, or array");
                return Err(DataError::value(&text).told_as(&text));
            };
            lengths.insert(key.clone().into(), len_i64(items).into());
            lists.push((key, items.clone()));
        }
        let count = lists.first().map_or(0, |(_, items)| items.len());
        if lists.iter().any(|(_, items)| items.len() != count) {
            let text = format!(
                "All value lists must have the same length. Found lengths: {}",
                Value::Dict(lengths).repr()
            );
            return Err(DataError::value(&text).told_as(&text));
        }
        let Some(start) = start else {
            return Err(DataError::value("Timezone-aware datetime required"));
        };
        let start = DbTimestamp::from_datetime(&start)?;
        let count = i64::try_from(count).unwrap_or(i64::MAX);
        let datetimes = generate_timestamps(start, count, total)?
            .map(DbTimestamp::to_datetime)
            .collect::<Result<Vec<_>>>()?;
        self.store_import_values(&datetimes, lists, &interval, options.replace_covered)
    }

    /// `import_from_dataframe(df, key_prefix, start_datetime, interval)` of a frame
    /// `to_dataframe` built: the values of the writable columns with the prefix at the
    /// date-times of the index; `None` and NaN are skipped. A frame without rows has no
    /// date-time index: it needs a start (the argument or the start of the energy
    /// management) and imports nothing.
    ///
    /// # Errors
    ///
    /// `ValueError("Timezone-aware datetime required")` for a frame without rows and
    /// without start; `ValueError` for a frame without an importable column and
    /// `ValueError("Error processing values for key '<column>': <error>")` for a value
    /// that fails.
    pub fn import_from_dataframe(&mut self, frame: &Frame, options: &ImportOptions) -> Result<()> {
        let zone = self.import_timezone();
        let index = match &frame.index {
            Some(index) => {
                let mut out = Vec::with_capacity(index.len());
                for dt in index {
                    // `_localize_import_index` drops skipped and orders repeated hours.
                    if dt.timezone().is_none() {
                        return Err(DataError::not_supported(
                            "a data frame index without a time zone",
                        ));
                    }
                    match datetime_in(&from_datetime(dt.clone()), Some(&zone)) {
                        Ok(dt) => out.push(dt),
                        Err(e) if value_or_type_error(&e) => {
                            return Err(DataError::value(format!(
                                "Invalid datetime index in DataFrame: {}",
                                py_str(&e)
                            )));
                        }
                        Err(e) => return Err(e.into()),
                    }
                }
                Some(out)
            }
            None => None,
        };
        let writable = self.record_keys_writable();
        // The index of a data frame may come as a column, too.
        let columns = || frame.columns.iter().filter(|c| c.name != DATE_TIME);
        let values: ImportValues = columns()
            .filter(|c| {
                c.name.starts_with(options.key_prefix.as_str()) && writable.contains(&c.name)
            })
            .map(|c| (c.name.clone(), c.values.to_values()))
            .collect();
        if values.is_empty() {
            let names = columns().map(|c| c.name.clone()).collect();
            return self.no_import_key(names, &options.key_prefix);
        }
        let Some(index) = index else {
            if options.start_datetime.is_none() && options.ems_start.is_none() {
                return Err(DataError::value("Timezone-aware datetime required"));
            }
            // No rows: nothing to import.
            return Ok(());
        };
        let interval = duration_of(&Value::Str("1 hour".into()))?;
        self.store_import_values(&index, values, &interval, options.replace_covered)
    }

    /// `import_from_json(json_str, key_prefix, start_datetime, interval)`: the text as
    /// `PydanticDateTimeDataFrame` (imported without the arguments), else as
    /// `PydanticDateTimeData` (likewise), else as plain JSON dict.
    ///
    /// # Errors
    ///
    /// `ValueError("Invalid JSON string '<text>': <error>")` when the last form fails;
    /// the errors of a frame import; an exception other than `ValidationError` that a
    /// model validator raises. [`DataError::untold`] is the error without the text.
    pub fn import_from_json(&mut self, json_str: &str, options: &ImportOptions) -> Result<()> {
        let text = pystr::strip(json_str);
        let quoted = (text.starts_with('\'') && text.ends_with('\''))
            || (text.starts_with('"') && text.ends_with('"'));
        let text = if quoted {
            // `json_str[1:-1]`: empty for a text of one quote.
            let mut chars = text.chars();
            chars.next();
            chars.next_back();
            chars.as_str()
        } else {
            text
        };
        let text = pystr::strip(text);
        self.import_json_text(text, options).map_err(|error| {
            if error.class == "NotSupported" {
                return error;
            }
            let told = error.told.clone().unwrap_or_else(|| told_reason(&error));
            let size = text.chars().count();
            error.told_as(format!("Invalid JSON string (str of size {size}): {told}"))
        })
    }

    fn import_json_text(&mut self, text: &str, options: &ImportOptions) -> Result<()> {
        let zone = self.import_timezone();
        let validate = |class: &Arc<ModelClass>| {
            with_naive_input_timezone(&zone, || model::model_validate_json(class, text, None))
        };
        match validate(&datetime_dataframe_model()) {
            Ok(frame) => {
                let frame = to_dataframe(&frame)?;
                return self.import_from_dataframe(&frame, &options.defaults());
            }
            Err(ModelError::Validation(_)) => {}
            Err(ModelError::Raised(error)) => return Err(DataError::from_value_error(&error)),
        }
        match validate(&datetime_data_model()) {
            Ok(data) => {
                let dict = datetime_data_to_dict(&data)?;
                return self.import_from_dict(&dict, &options.defaults());
            }
            Err(ModelError::Validation(_)) => {}
            Err(ModelError::Raised(error)) => return Err(DataError::from_value_error(&error)),
        }
        let result = pyjson::loads(text)
            .map_err(DataError::from_core)
            .and_then(|data| self.import_from_dict(&data, options));
        match result {
            Err(e) if e.class == "NotSupported" => Err(e),
            Err(e) => {
                let told = match &e.told {
                    Some(told) => told.clone(),
                    // Reason and position.
                    None if e.class == "JSONDecodeError" => e.py_str(),
                    None => told_reason(&e),
                };
                Err(
                    DataError::value(format!("Invalid JSON string '{text}': {}", e.py_str()))
                        .caused_by(&e)
                        .told_as(told),
                )
            }
            Ok(()) => Ok(()),
        }
    }

    /// `import_from_file(import_file_path, key_prefix, start_datetime, interval)`: the file
    /// read as UTF-8 text with universal newlines, then [`DataSequence::import_from_json`].
    ///
    /// # Errors
    ///
    /// The `OSError` of reading (with its errno, subclass and file name),
    /// `UnicodeDecodeError`, and the errors of [`DataSequence::import_from_json`].
    pub fn import_from_file(
        &mut self,
        fs: &Fs,
        path: &PyPath,
        options: &ImportOptions,
    ) -> Result<()> {
        let text = read_data_file(fs, path)?;
        self.import_from_json(&text, options)
    }
}

fn len_i64(items: &[Value]) -> i64 {
    i64::try_from(items.len()).unwrap_or(i64::MAX)
}

/// Read the regular JSON files EOS uses, excluding devices and unbounded streams.
pub(crate) const FILE_LIMIT: u64 = 128 * 1024 * 1024;
pub(crate) fn read_data_file(fs: &Fs, path: &PyPath) -> Result<String> {
    const LIMIT: u64 = FILE_LIMIT;
    if !path.as_bytes().contains(&0) {
        let meta = fs.stat(path)?;
        if (!meta.is_file() && !meta.is_dir()) || meta.len() > LIMIT {
            return Err(DataError::not_supported(
                "Expected a regular data file up to 128 MiB",
            ));
        }
    }
    Ok(fs.read_text(path)?)
}
