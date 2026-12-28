//! `core/dataabc.py`: `DataRecord`, a record of values at one date-time.
//!
//! A record class is a model class of `eos-pydantic` ([`RecordClass::new`]): the fields
//! `date_time` and `configured_data` of `DataRecord`, the fields and computed fields of the
//! subclass, the validator that moves the configured keys into `configured_data` and the
//! validator that converts `date_time` with `to_datetime`. A record is an instance of it
//! ([`DataRecord`]). The configured keys are an input of the class: Python reads them from
//! the configuration at every call (`configured_data_keys`); a caller whose configuration
//! changes builds a new class.

use std::sync::Arc;

use eos_coremodel::pydantic::pydantic_base_config;
use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::schema::{
    Config, Field, FieldValidatorFn, ModelBuilder, ModelClass, ModelValidatorFn, Type,
};
use eos_pydantic::serialize::{self, DumpOptions};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, ModelInstance, PyErrorValue, Value};
use eos_pydantic_time::objects::{as_datetime, from_datetime};
use eos_pydantic_time::value::{fn_error, to_input};
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, to_datetime};

use crate::difflib;
use crate::error::{DataError, Result};

/// The name of the field that holds the configured values.
pub const CONFIGURED_DATA: &str = "configured_data";
/// The name of the date-time field.
pub const DATE_TIME: &str = "date_time";

/// A subclass of `DataRecord`: its model class, its configured keys
/// (`configured_data_keys()`) and the keys its `record_keys` leave out.
#[derive(Clone)]
pub struct RecordClass {
    /// The model class.
    pub model: Arc<ModelClass>,
    configured: Option<Vec<String>>,
    hidden: Vec<String>,
    /// `PVForecastProvider._measured_key`: the key of measured values that are stored along
    /// with a forecast, and the keys of that forecast.
    pub measured: Option<(&'static str, &'static [&'static str])>,
}

impl std::fmt::Debug for RecordClass {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "RecordClass({})", self.model.name)
    }
}

/// `DataRecord.transform_to_datetime`: `None` stays, anything else is `to_datetime(value)`.
fn transform_to_datetime(value: &Value) -> std::result::Result<Value, FnError> {
    if matches!(value, Value::None) {
        return Ok(Value::None);
    }
    let Some(input) = to_input(value) else {
        return Err(FnError::Other(PyErrorValue {
            class: "ValueError".into(),
            message: format!("Unsupported date input type: {}", value.repr()),
        }));
    };
    match to_datetime(&input, &Input::None, &Input::None, false, false) {
        Ok(Formatted::Value(dt)) => Ok(from_datetime(dt)),
        Ok(Formatted::Text(text)) => Ok(Value::Str(text)),
        Err(error) => Err(fn_error(&error)),
    }
}

/// `DataRecord.init_configured_field_like_data`: moves the configured keys of a dict input
/// into its `configured_data` (created at the end where missing).
fn init_configured(configured: &[String], data: &Value) -> std::result::Result<Value, FnError> {
    let Value::Dict(dict) = data else {
        return Ok(data.clone());
    };
    let mut rest = Dict::new();
    let mut extracted: Vec<(Value, Value)> = Vec::new();
    for (key, value) in dict.iter() {
        if key
            .as_str_like()
            .is_some_and(|k| configured.iter().any(|c| c == k))
        {
            extracted.push((key.clone(), value.clone()));
        } else {
            rest.insert(key.clone(), value.clone());
        }
    }
    if extracted.is_empty() {
        return Ok(data.clone());
    }
    let slot = Value::Str(CONFIGURED_DATA.to_owned());
    let mut target = match rest.get(&slot) {
        None => Dict::new(),
        Some(Value::Dict(existing)) => existing.clone(),
        Some(other) => {
            return Err(FnError::Other(PyErrorValue {
                class: "AttributeError".into(),
                message: format!("'{}' object has no attribute 'update'", type_name(other)),
            }));
        }
    };
    for (key, value) in extracted {
        target.insert(key, value);
    }
    rest.insert(slot, Value::Dict(target));
    Ok(Value::Dict(rest))
}

/// The Python type name of a value, for messages.
fn type_name(value: &Value) -> &'static str {
    match value {
        Value::None => "NoneType",
        Value::Bool(_) => "bool",
        Value::Int(_) => "int",
        Value::Float(_) => "float",
        Value::Str(_) => "str",
        Value::Bytes(_) => "bytes",
        Value::List(_) => "list",
        Value::Tuple(_) => "tuple",
        Value::Dict(_) => "dict",
        Value::Set(_) => "set",
        Value::FrozenSet(_) => "frozenset",
        _ => "object",
    }
}

impl RecordClass {
    /// `class <name>(DataRecord)`: `extend` adds the fields and computed fields of the
    /// subclass; `configured` is `configured_data_keys()`, `hidden` the keys the subclass's
    /// `record_keys` and `record_keys_writable` leave out (`sample_quality` of
    /// `MeasurementDataRecord`).
    #[must_use]
    pub fn new(
        name: &str,
        configured: Option<Vec<String>>,
        hidden: &[&str],
        extend: impl FnOnce(ModelBuilder) -> ModelBuilder,
    ) -> Self {
        let keys = configured.clone().unwrap_or_default();
        let builder = ModelBuilder::new(name)
            .config(Config {
                populate_by_name: true,
                populate_by_name_given: true,
                ..pydantic_base_config()
            })
            .private_attr("_uuid", || Value::Str(eos_coremodel::pydantic::uuid4()))
            .field(
                DATE_TIME,
                Type::Optional(Box::new(eos_pydantic_time::pendulum_datetime())),
                with_extra(Field::default(Value::None), "DateTime"),
            )
            .field(
                CONFIGURED_DATA,
                Type::Dict(Box::new(Type::Str), Box::new(Type::Any)),
                with_extra(
                    Field::factory("dict", || Value::Dict(Dict::new())),
                    "Configured field like data",
                ),
            );
        let builder = extend(builder)
            .model_validator(
                "init_configured_field_like_data",
                ModelValidatorFn::Before(Arc::new(move |data, _| init_configured(&keys, data))),
            )
            .field_validator(
                &[DATE_TIME],
                "transform_to_datetime",
                FieldValidatorFn::Before(Arc::new(|value, _| transform_to_datetime(value))),
            );
        Self {
            model: builder.build(),
            configured,
            hidden: hidden.iter().map(|h| (*h).to_owned()).collect(),
            measured: None,
        }
    }

    /// The class name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.model.name
    }

    /// `configured_data_keys()`.
    #[must_use]
    pub fn configured_data_keys(&self) -> Option<&[String]> {
        self.configured.as_deref()
    }

    fn is_configured(&self, key: &str) -> bool {
        self.configured
            .as_ref()
            .is_some_and(|keys| keys.iter().any(|k| k == key))
    }

    fn is_model_field(&self, key: &str) -> bool {
        self.model.fields.iter().any(|f| f.name == key)
    }

    fn is_computed(&self, key: &str) -> bool {
        self.model.computed.iter().any(|c| c.name == key)
    }

    /// `record_keys()`: the fields, the computed fields and the configured keys, without
    /// `configured_data`.
    #[must_use]
    pub fn record_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.model.fields.iter().map(|f| f.name.clone()).collect();
        keys.extend(self.model.computed.iter().map(|c| c.name.clone()));
        if let Some(pos) = keys.iter().position(|k| k == CONFIGURED_DATA) {
            keys.remove(pos);
        }
        if let Some(configured) = &self.configured {
            keys.extend(configured.iter().cloned());
        }
        keys.retain(|k| !self.hidden.contains(k));
        keys
    }

    /// `record_keys_writable()`: the fields and the configured keys, without
    /// `configured_data`.
    #[must_use]
    pub fn record_keys_writable(&self) -> Vec<String> {
        let mut keys: Vec<String> = self.model.fields.iter().map(|f| f.name.clone()).collect();
        if let Some(pos) = keys.iter().position(|k| k == CONFIGURED_DATA) {
            keys.remove(pos);
        }
        if let Some(configured) = &self.configured {
            keys.extend(configured.iter().cloned());
        }
        keys.retain(|k| !self.hidden.contains(k));
        keys
    }

    /// Whether `key` is in `record_keys()`.
    #[must_use]
    pub fn has_key(&self, key: &str) -> bool {
        !self.hidden.iter().any(|h| h == key)
            && key != CONFIGURED_DATA
            && (self.is_model_field(key) || self.is_computed(key) || self.is_configured(key))
    }

    /// Whether `key` is in `record_keys_writable()`.
    #[must_use]
    pub fn has_writable_key(&self, key: &str) -> bool {
        !self.hidden.iter().any(|h| h == key)
            && key != CONFIGURED_DATA
            && (self.is_model_field(key) || self.is_configured(key))
    }

    /// `RecordClass(**data)` / `RecordClass.model_validate(data)`.
    ///
    /// # Errors
    ///
    /// The `ValidationError` of a field, an exception of `to_datetime` other than
    /// `ValueError`.
    pub fn create(&self, data: Vec<(String, Value)>) -> Result<DataRecord> {
        let input = Value::Dict(Dict::from_str_pairs(data));
        self.validate(&input)
    }

    /// `RecordClass.model_validate(value)` of any input (a dict of a JSON record).
    ///
    /// # Errors
    ///
    /// As [`RecordClass::create`].
    pub fn validate(&self, input: &Value) -> Result<DataRecord> {
        let value =
            model::model_validate(&self.model, input, None).map_err(DataError::from_model)?;
        Ok(DataRecord(value))
    }

    /// Whether the record is an instance of this class (by name, as `_validate_record`).
    #[must_use]
    pub fn is_class_of(&self, record: &DataRecord) -> bool {
        record
            .model()
            .is_some_and(|m| m.class.name == self.model.name)
    }

    /// `getattr(record, key)` (`DataRecord.__getattr__`).
    ///
    /// # Errors
    ///
    /// `AttributeError` for a key that is no field, computed field or configured key; the
    /// exception of a computed field.
    pub fn get(&self, record: &DataRecord, key: &str) -> Result<Value> {
        let Some(model) = record.model() else {
            return Err(self.no_attribute(key));
        };
        if self.is_model_field(key) {
            return Ok(model.get(key).cloned().unwrap_or(Value::None));
        }
        if let Some(computed) = self.model.computed.iter().find(|c| c.name == key) {
            return (computed.func)(model).map_err(|e| DataError::from_value_error(&e));
        }
        if let Some(value) = record.configured_value(key) {
            return Ok(value.clone());
        }
        if self.is_configured(key) {
            return Ok(Value::None);
        }
        Err(self.no_attribute(key))
    }

    /// `getattr(record, key, None)`.
    #[must_use]
    pub fn get_or_none(&self, record: &DataRecord, key: &str) -> Value {
        self.get(record, key).unwrap_or(Value::None)
    }

    fn no_attribute(&self, key: &str) -> DataError {
        DataError::new(
            "AttributeError",
            format!("'{}' object has no attribute '{key}'", self.model.name),
        )
    }

    /// `setattr(record, key, value)` (`DataRecord.__setattr__`): a field is validated, a
    /// configured key is stored as it is. A new channel value of a `MeasurementDataRecord`
    /// has no quality until it is given: that of the replaced reading goes.
    ///
    /// # Errors
    ///
    /// The `ValidationError` of a field, `AttributeError` for another key.
    pub fn set(&self, record: &mut DataRecord, key: &str, value: Value) -> Result<()> {
        if self.is_model_field(key) {
            return model::setattr(&mut record.0, key, value).map_err(DataError::from_model);
        }
        if self.is_configured(key) {
            record.set_configured(key, value);
            record.remove_quality(key);
            return Ok(());
        }
        Err(self.no_attribute(key))
    }

    /// `delattr(record, key)` (`DataRecord.__delattr__`): a field is set to `None`
    /// (`configured_data` to `{}`), a configured value removed, with its quality.
    ///
    /// # Errors
    ///
    /// The `ValidationError` of a field that takes no `None`, `AttributeError` for another
    /// key.
    pub fn delete(&self, record: &mut DataRecord, key: &str) -> Result<()> {
        if self.is_model_field(key) {
            let empty = if key == CONFIGURED_DATA {
                Value::Dict(Dict::new())
            } else {
                Value::None
            };
            return model::setattr(&mut record.0, key, empty).map_err(DataError::from_model);
        }
        if record.remove_configured(key) || self.is_configured(key) {
            record.remove_quality(key);
            return Ok(());
        }
        Err(self.no_attribute(key))
    }

    /// `record.model_dump()`: the fields and the computed fields.
    ///
    /// # Errors
    ///
    /// The exception of a computed field.
    pub fn dump(&self, record: &DataRecord) -> Result<Value> {
        serialize::model_dump(&record.0, &DumpOptions::default())
            .map_err(|e| DataError::new(e.class, e.message))
    }

    /// The merge of `DataSequence._insert_by_datetime`: the set fields of `record` that are
    /// not `None` replace those of `stored`. Fields holding a dictionary, e.g.
    /// `configured_data`, are merged by key: a key with the value `None` clears the stored
    /// value, a missing key keeps it.
    ///
    /// # Errors
    ///
    /// The `ValidationError` of a field.
    pub fn merge(&self, stored: &mut DataRecord, record: &DataRecord) -> Result<()> {
        let Some(incoming) = record.model() else {
            return Ok(());
        };
        for (field, value) in &incoming.dict {
            let set = field == CONFIGURED_DATA || incoming.fields_set.contains(field);
            if !set || field == DATE_TIME || matches!(value, Value::None) {
                continue;
            }
            let value = match (value, stored.model().and_then(|m| m.get(field))) {
                (Value::Dict(new), Some(Value::Dict(old))) => {
                    if new.is_empty() {
                        continue;
                    }
                    let mut merged = old.clone();
                    for (key, value) in new.iter() {
                        merged.insert(key.clone(), value.clone());
                    }
                    Value::Dict(merged)
                }
                _ => value.clone(),
            };
            model::setattr(&mut stored.0, field, value).map_err(DataError::from_model)?;
        }
        Ok(())
    }

    /// The descriptions `key_from_description` matches: per model field the
    /// `json_schema_extra["description"]`, else its `description`, else `"-"`.
    #[must_use]
    pub fn field_descriptions(&self) -> Vec<(String, String)> {
        self.model
            .fields
            .iter()
            .map(|f| {
                let extra = match &f.field.json_schema_extra {
                    Some(Value::Dict(dict)) => dict
                        .get(&Value::Str("description".into()))
                        .and_then(|v| v.as_str_like().map(str::to_owned)),
                    _ => None,
                };
                let desc = extra
                    .or_else(|| f.field.description.clone())
                    .unwrap_or_else(|| "-".to_owned());
                (f.name.clone(), desc)
            })
            .collect()
    }

    /// `key_from_description(description, threshold)`: the field whose description is the
    /// closest match of `difflib.get_close_matches(description, ..., n=1, cutoff=threshold)`.
    ///
    /// # Errors
    ///
    /// `ValueError("cutoff must be in [0.0, 1.0]: ...")` of `get_close_matches`.
    pub fn key_from_description(
        &self,
        description: &str,
        threshold: f64,
    ) -> Result<Option<String>> {
        let descriptions: Vec<(String, String)> = self
            .field_descriptions()
            .into_iter()
            .filter(|(_, d)| !d.is_empty())
            .collect();
        let texts: Vec<&str> = descriptions.iter().map(|(_, d)| d.as_str()).collect();
        let Some(best) = difflib::get_close_match(description, &texts, threshold)? else {
            return Ok(None);
        };
        Ok(descriptions
            .iter()
            .find(|(_, d)| d == best)
            .map(|(k, _)| k.clone()))
    }

    /// `keys_from_descriptions(descriptions, threshold)`.
    ///
    /// # Errors
    ///
    /// As [`RecordClass::key_from_description`].
    pub fn keys_from_descriptions(
        &self,
        descriptions: &[String],
        threshold: f64,
    ) -> Result<Vec<Option<String>>> {
        descriptions
            .iter()
            .map(|d| self.key_from_description(d, threshold))
            .collect()
    }
}

/// The field with `json_schema_extra={"description": text}`.
fn with_extra(mut field: Field, text: &str) -> Field {
    field.json_schema_extra = Some(description_extra(text));
    field
}

/// `{"description": text}`.
fn description_extra(text: &str) -> Value {
    Value::Dict(Dict::from_str_pairs(vec![(
        "description".to_owned(),
        Value::Str(text.to_owned()),
    )]))
}

/// An instance of a record class.
#[derive(Clone, Debug)]
pub struct DataRecord(pub Value);

impl DataRecord {
    /// The model instance.
    #[must_use]
    pub fn model(&self) -> Option<&ModelInstance> {
        match &self.0 {
            Value::Model(model) => Some(model),
            _ => None,
        }
    }

    fn model_mut(&mut self) -> Option<&mut ModelInstance> {
        match &mut self.0 {
            Value::Model(model) => Some(model),
            _ => None,
        }
    }

    /// The class name.
    #[must_use]
    pub fn class_name(&self) -> &str {
        self.model().map_or("", |m| m.class.name.as_str())
    }

    /// `record.date_time`.
    #[must_use]
    pub fn date_time(&self) -> Option<&DateTime> {
        self.model()
            .and_then(|m| m.get(DATE_TIME))
            .and_then(as_datetime)
    }

    /// `record.configured_data[key]`.
    #[must_use]
    pub fn configured_value(&self, key: &str) -> Option<&Value> {
        match self.model()?.get(CONFIGURED_DATA)? {
            Value::Dict(dict) => dict.get(&Value::Str(key.to_owned())),
            _ => None,
        }
    }

    /// The keys of `record.configured_data` in order.
    #[must_use]
    pub fn configured_keys(&self) -> Vec<String> {
        match self.model().and_then(|m| m.get(CONFIGURED_DATA)) {
            Some(Value::Dict(dict)) => dict
                .iter()
                .filter_map(|(k, _)| k.as_str_like().map(str::to_owned))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn configured_dict(&mut self) -> Option<&mut Dict> {
        let model = self.model_mut()?;
        let slot = model.dict.iter_mut().find(|(k, _)| k == CONFIGURED_DATA)?;
        match &mut slot.1 {
            Value::Dict(dict) => Some(dict),
            _ => None,
        }
    }

    /// `record.configured_data[key] = value`.
    pub fn set_configured(&mut self, key: &str, value: Value) {
        if let Some(dict) = self.configured_dict() {
            dict.insert(Value::Str(key.to_owned()), value);
        }
    }

    /// `del record.configured_data[key]`; whether it was there.
    pub fn remove_configured(&mut self, key: &str) -> bool {
        self.configured_dict()
            .is_some_and(|dict| dict.remove(&Value::Str(key.to_owned())).is_some())
    }

    /// `record.sample_quality.pop(key, None)` of a `MeasurementDataRecord`.
    fn remove_quality(&mut self, key: &str) {
        if let Some(model) = self.model_mut()
            && let Some((_, Value::Dict(quality))) =
                model.dict.iter_mut().find(|(k, _)| k == "sample_quality")
        {
            quality.remove(&Value::Str(key.to_owned()));
        }
    }

    /// `record.date_time = dt` without validation (`_validate_record` assigns the result
    /// of `to_datetime`, which the validator leaves as it is).
    ///
    /// # Errors
    ///
    /// The `ValidationError` of the assignment.
    pub fn set_date_time(&mut self, dt: DateTime) -> Result<()> {
        model::setattr(&mut self.0, DATE_TIME, from_datetime(dt)).map_err(DataError::from_model)
    }
}

/// `ModelError` of a record operation.
impl From<ModelError> for DataError {
    fn from(error: ModelError) -> Self {
        Self::from_model(error)
    }
}
