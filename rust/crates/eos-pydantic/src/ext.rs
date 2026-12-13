//! The two types of the standard library that EOS's models hold, added through the
//! extension point (`ExtType`, `ExtObject`, `CustomValidator`): `pathlib.Path` with the
//! schema pydantic 2.14.4 builds for it (`_generate_schema.py:_path_schema`) and
//! `uuid.UUID` with pydantic-core's own validator (`validators/uuid.rs`).

use std::any::Any;
use std::cmp::Ordering;
use std::sync::Arc;

use num_bigint::BigInt;

use crate::errors::{ErrorKind, ValError, ValResult};
use crate::json::JsonValue;
use crate::schema::{ExtType, Type};
use crate::validate::{
    CoreSchema, CustomValidator, Exactness, FnError, Input, State, StrConstraints,
};
use crate::value::{ExtObject, ExtValue, Int, PyErrorValue, Value, py_hash};

// --------------------------------------------------------------------------------------
// pathlib
// --------------------------------------------------------------------------------------

/// A `pathlib.PurePosixPath` or `pathlib.PosixPath`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathObject {
    /// Whether it is a concrete `PosixPath` (`Path(...)`), else a `PurePosixPath`.
    pub concrete: bool,
    /// `str(path)`.
    pub text: String,
}

impl PathObject {
    /// `PurePosixPath(text)`: the text normalized as pathlib 3.13 does (`_parse_path`,
    /// `_format_parsed_parts`).
    #[must_use]
    pub fn new(text: &str, concrete: bool) -> Self {
        let (root, rest) = if !text.starts_with('/') {
            ("", text)
        } else if !text[1..].starts_with('/') || text[2..].starts_with('/') {
            ("/", text.trim_start_matches('/'))
        } else {
            ("//", &text[2..])
        };
        let parts: Vec<&str> = rest
            .split('/')
            .filter(|p| !p.is_empty() && *p != ".")
            .collect();
        let joined = parts.join("/");
        let text = if root.is_empty() {
            if joined.is_empty() {
                ".".to_owned()
            } else {
                joined
            }
        } else {
            format!("{root}{joined}")
        };
        Self { concrete, text }
    }

    /// Returns the path as a value.
    #[must_use]
    pub fn value(self) -> Value {
        Value::Ext(ExtValue(Arc::new(self)))
    }
}

impl ExtObject for PathObject {
    fn type_name(&self) -> &str {
        if self.concrete {
            "PosixPath"
        } else {
            "PurePosixPath"
        }
    }

    fn repr(&self) -> String {
        format!(
            "{}({})",
            self.type_name(),
            eos_pvlib::pystr::repr(&self.text)
        )
    }

    fn str(&self) -> String {
        self.text.clone()
    }

    /// pydantic-core knows `pathlib.Path` and its subclasses, not `PurePath`.
    fn json_str(&self) -> Option<String> {
        self.concrete.then(|| self.text.clone())
    }

    fn class_repr(&self) -> String {
        format!("<class 'pathlib._local.{}'>", self.type_name())
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|other| other.text == self.text)
    }

    /// `PurePath.__lt__`: the parts of the texts split at `/`, of the same flavour.
    fn try_order(&self, other: &dyn ExtObject) -> Option<Result<Ordering, PyErrorValue>> {
        let other = other.as_any().downcast_ref::<Self>()?;
        Some(Ok(self.text.split('/').cmp(other.text.split('/'))))
    }

    fn is_instance_of(&self, class: &str) -> bool {
        match class {
            "Path" | "PosixPath" => self.concrete,
            "PurePath" | "PurePosixPath" => true,
            _ => false,
        }
    }

    fn as_any(&self) -> &dyn Any {
        self
    }
}

fn is_path(value: &Value) -> bool {
    matches!(value, Value::Ext(ext) if ext.0.is_instance_of("Path"))
}

/// `pathlib.Path` as a field type.
pub struct PathType;

impl PathType {
    /// Returns the annotation `Path`.
    #[must_use]
    pub fn annotation() -> Type {
        Type::Ext(Arc::new(Self))
    }
}

impl ExtType for PathType {
    fn name(&self) -> &str {
        "Path"
    }

    fn class_repr(&self) -> String {
        "<class 'pathlib._local.Path'>".into()
    }

    fn core_schema(&self) -> CoreSchema {
        let strict_str = || CoreSchema::Str {
            strict: true,
            constraints: StrConstraints::default(),
        };
        let path_validator = |inner: CoreSchema| CoreSchema::After {
            func: Arc::new(|value: &Value, _| match value {
                Value::Str(text) => Ok(PathObject::new(text, true).value()),
                _ => Err(FnError::Custom {
                    type_name: "path_type".into(),
                    message: "Input is not a valid path".into(),
                }),
            }),
            name: "path_validator".into(),
            inner: Box::new(inner),
        };
        let instance_schema = || CoreSchema::JsonOrPython {
            json: Box::new(path_validator(strict_str())),
            python: Box::new(CoreSchema::IsInstance {
                class: "Path".into(),
                check: is_path,
            }),
        };
        CoreSchema::LaxOrStrict {
            lax: Box::new(CoreSchema::Union {
                choices: vec![instance_schema(), path_validator(strict_str())],
                custom_error: Some((
                    "path_type".into(),
                    "Input is not a valid path for <class 'pathlib._local.Path'>".into(),
                )),
                strict: false,
            }),
            strict_schema: Box::new(instance_schema()),
            strict: false,
        }
    }
}

// --------------------------------------------------------------------------------------
// uuid
// --------------------------------------------------------------------------------------

/// A `uuid.UUID`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UuidObject(pub crate::uuid::Uuid);

impl UuidObject {
    /// Returns the UUID as a value.
    #[must_use]
    pub fn value(self) -> Value {
        Value::Ext(ExtValue(Arc::new(self)))
    }
}

impl ExtObject for UuidObject {
    fn type_name(&self) -> &str {
        "UUID"
    }

    fn class_repr(&self) -> String {
        "<class 'uuid.UUID'>".into()
    }

    fn repr(&self) -> String {
        format!("UUID('{}')", self.0.hyphenated())
    }

    fn str(&self) -> String {
        self.0.hyphenated().to_string()
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        other
            .as_any()
            .downcast_ref::<Self>()
            .is_some_and(|other| other.0 == self.0)
    }

    /// `UUID.__lt__`: the ints.
    fn try_order(&self, other: &dyn ExtObject) -> Option<Result<Ordering, PyErrorValue>> {
        let other = other.as_any().downcast_ref::<Self>()?;
        Some(Ok(self.0.as_u128().cmp(&other.0.as_u128())))
    }

    fn is_instance_of(&self, class: &str) -> bool {
        class == "UUID"
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn py_hash(&self) -> Option<i64> {
        py_hash(&Value::Int(Int::from_big(BigInt::from(self.0.as_u128()))))
    }
}

/// `UuidValidator` of pydantic-core.
#[derive(Debug)]
struct UuidValidator;

impl UuidValidator {
    fn parse(input: Input<'_>) -> ValResult<crate::uuid::Uuid> {
        let parsing = |e: crate::uuid::UuidError| {
            ValError::new(
                ErrorKind::new("uuid_parsing", vec![("error", Value::Str(e.to_string()))]),
                input.to_value(),
            )
        };
        // `validate_str(strict=True)`: a str and a str subclass (a str enum member).
        let text = match input {
            Input::Py(value) => value.as_str_like(),
            Input::Json(JsonValue::Str(text)) => Some(text.as_str()),
            Input::Key(text) => Some(text),
            Input::Json(_) => None,
        };
        if let Some(text) = text {
            return crate::uuid::Uuid::parse_str(text).map_err(parsing);
        }
        match input {
            Input::Py(Value::Bytes(bytes)) => {
                if let Ok(text) = std::str::from_utf8(bytes)
                    && let Ok(uuid) = crate::uuid::Uuid::parse_str(text)
                {
                    return Ok(uuid);
                }
                crate::uuid::Uuid::from_slice(bytes).map_err(parsing)
            }
            _ => Err(ValError::new(
                ErrorKind::simple("uuid_type"),
                input.to_value(),
            )),
        }
    }
}

impl CustomValidator for UuidValidator {
    fn name(&self) -> String {
        "uuid".into()
    }

    fn validate(&self, input: Input<'_>, state: &mut State) -> ValResult<Value> {
        validate_uuid(input, state, false)
    }

    fn with_strict(&self, strict: bool) -> Option<Arc<dyn CustomValidator>> {
        Some(Arc::new(StrictUuidValidator { strict }))
    }
}

/// The uuid schema with `strict` set (`Annotated[UUID, Strict()]`).
#[derive(Debug)]
struct StrictUuidValidator {
    strict: bool,
}

impl CustomValidator for StrictUuidValidator {
    fn name(&self) -> String {
        "uuid".into()
    }

    fn validate(&self, input: Input<'_>, state: &mut State) -> ValResult<Value> {
        validate_uuid(input, state, self.strict)
    }

    fn with_strict(&self, strict: bool) -> Option<Arc<dyn CustomValidator>> {
        Some(Arc::new(StrictUuidValidator { strict }))
    }
}

/// `UuidValidator.validate` of pydantic-core with the schema's `strict`.
fn validate_uuid(input: Input<'_>, state: &mut State, strict: bool) -> ValResult<Value> {
    {
        if let Input::Py(value @ Value::Ext(ext)) = input
            && ext.0.is_instance_of("UUID")
        {
            return Ok(value.clone());
        }
        if state.strict_or(strict) && state.input_type == crate::errors::InputType::Python {
            return Err(ValError::new(
                ErrorKind::new("is_instance_of", vec![("class", Value::Str("UUID".into()))]),
                input.to_value(),
            ));
        }
        // A coercion from Python; a UUID string in JSON is an exact match.
        if state.input_type == crate::errors::InputType::Python {
            state.floor_exactness(Exactness::Lax);
        }
        UuidValidator::parse(input).map(|uuid| UuidObject(uuid).value())
    }
}

/// `uuid.UUID` as a field type.
pub struct UuidType;

impl UuidType {
    /// Returns the annotation `UUID`.
    #[must_use]
    pub fn annotation() -> Type {
        Type::Ext(Arc::new(Self))
    }
}

impl ExtType for UuidType {
    fn name(&self) -> &str {
        "UUID"
    }

    fn class_repr(&self) -> String {
        "<class 'uuid.UUID'>".into()
    }

    fn core_schema(&self) -> CoreSchema {
        CoreSchema::Custom(Arc::new(UuidValidator))
    }
}
