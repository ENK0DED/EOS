//! The errors of the schema generation.

use std::fmt;

/// The address of pydantic 2.14's error documentation, before the error code
/// (`PydanticErrorMixin.__str__`).
pub(crate) const ERRORS_URL: &str = "https://errors.pydantic.dev/2.14/u/";

/// An error of the schema generation: one pydantic raises, or a declaration the port does
/// not cover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaError {
    /// `PydanticInvalidForJsonSchema`: a part of the core schema has no JSON Schema, with
    /// its `message` (`Cannot generate a JsonSchema for
    /// core_schema.PlainValidatorFunctionSchema ({'type': 'no-info', 'function': <function
    /// f at 0x...>})`). The text (`Display`) adds the link to the error's documentation, as
    /// `str()` of the Python error does.
    ///
    /// The function's dict is written from what `eos-pydantic` declares: its name stands
    /// for `__qualname__`, the address is that of the Rust function, and the type is
    /// always `'no-info'` (the declaration does not say whether the function takes
    /// `info`).
    InvalidForJsonSchema(String),
    /// `PydanticSerializationError`: a value of `examples` or `json_schema_extra` that
    /// `to_jsonable_python` cannot convert (pydantic raises it for `examples` when it builds
    /// the class, for `json_schema_extra` when it writes the schema), or a default that
    /// pydantic leaves out with a warning.
    Serialization(String),
    /// `UnicodeDecodeError`: bytes that are not UTF-8 in a value `to_jsonable_python`
    /// converts, with the message pydantic-core gives it (`'utf-8' codec can't decode byte
    /// 0xff in position 0: invalid utf-8`).
    UnicodeDecode(String),
    /// An exception pydantic or Python raises for a declaration it refuses: its class
    /// (`ValueError`, `TypeError`, `KeyError`, `LookupError`, `PydanticUserError`) and its
    /// text.
    Declaration(&'static str, String),
    /// A declaration the port leaves out (`PORTING.md` lists them), with what it is.
    Unsupported(String),
    /// A class without the facts of Python the schema reads (module, qualified name,
    /// docstring): see [`crate::Registry`].
    MissingClassInfo(String),
}

impl SchemaError {
    /// The exception `eos-pydantic` raises for a declaration, as a [`SchemaError::Declaration`]
    /// of its class; [`SchemaError::Unsupported`] for a class the port does not name.
    pub(crate) fn raised(error: &eos_pydantic::value::PyErrorValue) -> Self {
        const CLASSES: [&str; 8] = [
            "SchemaError",
            "RuntimeError",
            "TypeError",
            "ValueError",
            "KeyError",
            "RecursionError",
            "PydanticUserError",
            "PydanticSchemaGenerationError",
        ];
        match CLASSES.iter().find(|class| **class == error.class) {
            Some(class) => Self::Declaration(class, error.message.clone()),
            None => Self::Unsupported(format!(
                "the exception {} of a declaration: {}",
                error.class, error.message
            )),
        }
    }
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidForJsonSchema(message) => write!(
                f,
                "{message}\n\nFor further information visit {ERRORS_URL}invalid-for-json-schema"
            ),
            Self::Serialization(message)
            | Self::UnicodeDecode(message)
            | Self::Declaration(_, message) => f.write_str(message),
            Self::Unsupported(what) => write!(f, "not ported: {what}"),
            Self::MissingClassInfo(name) => {
                write!(
                    f,
                    "the registry has no module, qualified name and docstring of {name}"
                )
            }
        }
    }
}

impl std::error::Error for SchemaError {}

impl eos_numeric::PyException for SchemaError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::InvalidForJsonSchema(_) => "PydanticInvalidForJsonSchema",
            Self::Serialization(_) => "PydanticSerializationError",
            Self::UnicodeDecode(_) => "UnicodeDecodeError",
            Self::Declaration(class, _) => class,
            Self::Unsupported(_) => "NotPorted",
            Self::MissingClassInfo(_) => "MissingClassInfo",
        }
    }
}

/// An error of a generation with the warnings (`PydanticJsonSchemaWarning`) emitted before
/// it: Python emits a warning when it occurs, so an exception raised later does not take
/// the earlier warnings back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The error.
    pub error: SchemaError,
    /// The text of each warning emitted before the error, `"{detail} [{kind}]"`.
    pub warnings: Vec<String>,
}

impl From<SchemaError> for Failure {
    fn from(error: SchemaError) -> Self {
        Self {
            error,
            warnings: Vec::new(),
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(f)
    }
}

impl std::error::Error for Failure {}

impl eos_numeric::PyException for Failure {
    fn class_name(&self) -> &'static str {
        self.error.class_name()
    }
}
