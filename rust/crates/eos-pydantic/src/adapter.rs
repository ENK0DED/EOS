//! `pydantic.TypeAdapter`: validation against an annotation that is not a model class.
//!
//! The adapter builds the core schema of the annotation with the default config, as
//! `TypeAdapter(annotation)` does. Its `ValidationError` is titled with the name of the
//! outermost validator (`get_name`): `int`, `constrained-int`, `nullable[constrained-int]`,
//! `literal['A','B']`, `list[int]`.

use crate::errors::InputType;
use crate::model::{Error, ValidateOptions, into_error, parse_json};
use crate::schema::{Config, SerMode, Type, type_schema};
use crate::serialize::{DumpOptions, SerializationError};
use crate::validate::{CoreSchema, Input, State, validate};
use crate::value::{PyErrorValue, Value};

/// `TypeAdapter(annotation)`.
#[derive(Clone)]
pub struct TypeAdapter {
    annotation: Type,
    schema: CoreSchema,
}

impl TypeAdapter {
    /// `TypeAdapter(annotation)`.
    ///
    /// # Panics
    ///
    /// On an annotation pydantic refuses when the adapter is made, as
    /// [`crate::schema::ModelBuilder::build`] does.
    #[must_use]
    pub fn new(annotation: &Type) -> Self {
        Self::try_new(annotation)
            .unwrap_or_else(|error| panic!("{}: {}", error.class, error.message))
    }

    /// `TypeAdapter(annotation)`, or the exception pydantic raises when the adapter is made.
    ///
    /// # Errors
    ///
    /// As [`crate::schema::ModelBuilder::try_build`].
    pub fn try_new(annotation: &Type) -> Result<Self, PyErrorValue> {
        // `TypeAdapter` takes the repr of its type: what the repr of a bound raises.
        if let Some(error) = crate::schema::type_repr_error(annotation) {
            return Err(error);
        }
        let schema = type_schema(annotation, &Config::default())?;
        if let Some(error) = crate::schema::build_error(&schema) {
            return Err(error);
        }
        Ok(Self {
            annotation: annotation.clone(),
            schema,
        })
    }

    /// `adapter.dump_python(value, mode=...)`: the value as the serializer of the annotation
    /// writes it.
    ///
    /// # Errors
    ///
    /// What the serializer raises, as `model_dump` raises it.
    pub fn dump_python(&self, value: &Value, mode: SerMode) -> Result<Value, SerializationError> {
        self.dump_python_with(value, mode, &DumpOptions::default())
    }

    /// `adapter.dump_python(value, mode=..., include=..., exclude=..., by_alias=...,
    /// exclude_unset=..., exclude_defaults=..., exclude_none=..., round_trip=...)`.
    /// `DumpOptions::default()` is Python's defaults (`by_alias=None` writes the field
    /// names, as no model config of the port sets `serialize_by_alias`); `warnings` changes
    /// no result, the port warns of nothing.
    ///
    /// # Errors
    ///
    /// What the serializer raises, as `model_dump` raises it.
    pub fn dump_python_with(
        &self,
        value: &Value,
        mode: SerMode,
        options: &DumpOptions,
    ) -> Result<Value, SerializationError> {
        crate::serialize::adapter_dump_python(value, &self.annotation, mode, options)
    }

    /// `adapter.dump_json(value, indent=indent)`, as text.
    ///
    /// # Errors
    ///
    /// What the serializer raises, as `model_dump_json` raises it.
    pub fn dump_json(
        &self,
        value: &Value,
        indent: Option<usize>,
    ) -> Result<String, SerializationError> {
        self.dump_json_with(value, indent, &DumpOptions::default())
    }

    /// `adapter.dump_json(value, indent=indent, by_alias=..., ...)` with the options of
    /// [`TypeAdapter::dump_python_with`] (`server/eos.py` dumps its response with
    /// `by_alias=True, warnings=False`).
    ///
    /// # Errors
    ///
    /// What the serializer raises, as `model_dump_json` raises it.
    pub fn dump_json_with(
        &self,
        value: &Value,
        indent: Option<usize>,
        options: &DumpOptions,
    ) -> Result<String, SerializationError> {
        crate::serialize::adapter_dump_json(value, &self.annotation, indent, options)
    }

    /// The title of the adapter's `ValidationError`.
    #[must_use]
    pub fn title(&self) -> String {
        self.schema.name()
    }

    /// `adapter.validate_python(data, strict=...)`.
    ///
    /// # Errors
    ///
    /// `PydanticUserError` for `by_alias=False` without `by_name=True`, checked first; the
    /// `ValidationError` of invalid data, or an exception of a validator function.
    pub fn validate_python(&self, data: &Value, options: ValidateOptions) -> Result<Value, Error> {
        options.check()?;
        let mut state = options.state();
        validate(&self.schema, Input::Py(data), &mut state)
            .map_err(|e| into_error(e, &self.title(), InputType::Python))
    }

    /// `adapter.validate_json(text, strict=...)`.
    ///
    /// # Errors
    ///
    /// `PydanticUserError` for `by_alias=False` without `by_name=True`, checked before the
    /// JSON is parsed; the `ValidationError` of invalid JSON or data, or an exception of a
    /// validator function.
    pub fn validate_json(&self, text: &str, options: ValidateOptions) -> Result<Value, Error> {
        options.check()?;
        let json = parse_json(text, &self.title())?;
        let mut state = State {
            input_type: InputType::Json,
            ..options.state()
        };
        validate(&self.schema, Input::Json(&json), &mut state)
            .map_err(|e| into_error(e, &self.title(), InputType::Json))
    }
}
