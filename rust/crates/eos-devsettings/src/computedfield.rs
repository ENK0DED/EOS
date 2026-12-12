//! The exceptions of the computed fields of the settings during a dump.
//!
//! A computed field of Python can raise, and the dump that evaluates it raises with it
//! (pydantic-core evaluates a computed field only where `include` and `exclude` keep it).
//! The computed fields of `eos-pydantic` cannot fail (`InstanceFn` returns a `Value`), so
//! the fields of this crate that can raise (the `effective_*` fields of the battery and the
//! inverter settings) report the exception here and give `None` to `eos-pydantic`. A dump
//! run through [`dump`] returns the first reported exception instead of its result; a dump
//! of `eos-pydantic` called directly keeps the `None`.
//!
//! WAITING FOR `eos-pydantic`: fallible computed fields, whose error ends the dump where
//! Python's would; this module is the stand-in.

use std::cell::RefCell;
use std::fmt;

use eos_pydantic::serialize::SerializationError;
use eos_pydantic::value::Value;

/// What a computed field raised: its class and `str()`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RaisedError {
    /// The class name (`RuntimeError`).
    pub class: String,
    /// `str(exception)`.
    pub message: String,
}

/// What a dump through [`dump`] raises.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DumpError {
    /// The error of the dump itself.
    Serialization(SerializationError),
    /// The exception of a computed field of this crate.
    Raised(RaisedError),
}

impl DumpError {
    /// The class name of the Python exception.
    #[must_use]
    pub fn class_name(&self) -> &str {
        match self {
            Self::Serialization(error) => error.class,
            Self::Raised(error) => &error.class,
        }
    }

    /// The message, `str(exception)`.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::Serialization(error) => &error.message,
            Self::Raised(error) => &error.message,
        }
    }
}

impl fmt::Display for DumpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for DumpError {}

impl eos_numeric::PyException for DumpError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Serialization(error) => error.class,
            Self::Raised(error) => crate::common::static_class(&error.class),
        }
    }
}

thread_local! {
    /// One slot per running [`dump`] of this thread, the innermost last: the first
    /// exception a computed field reported in it.
    static SCOPES: RefCell<Vec<Option<RaisedError>>> = const { RefCell::new(Vec::new()) };
}

/// Removes the slot of a [`dump`] when it ends, also by a panic of the dump.
struct Scope;

impl Drop for Scope {
    fn drop(&mut self) {
        SCOPES.with(|scopes| {
            scopes.borrow_mut().pop();
        });
    }
}

/// Runs a dump of `eos-pydantic` (`serialize::model_dump`, `model_dump_json_mode`,
/// `model_dump_json`, of the settings or of a model that holds them) so that the exception
/// of a computed field of this crate fails it as in Python.
///
/// # Errors
///
/// The first exception a computed field reported during the dump, else the error of the
/// dump. When both happen, the exception of the computed field is returned: the port does
/// not see which of the two Python would have met first.
pub fn dump<T>(run: impl FnOnce() -> Result<T, SerializationError>) -> Result<T, DumpError> {
    SCOPES.with(|scopes| scopes.borrow_mut().push(None));
    let scope = Scope;
    let result = run();
    let raised = SCOPES.with(|scopes| scopes.borrow_mut().last_mut().and_then(Option::take));
    drop(scope);
    match raised {
        Some(error) => Err(DumpError::Raised(error)),
        None => result.map_err(DumpError::Serialization),
    }
}

/// The value of a computed field that raised: `None` for `eos-pydantic`, the exception kept
/// for the innermost running [`dump`] unless it holds one already.
pub(crate) fn raised(class: &str, message: &str) -> Value {
    SCOPES.with(|scopes| {
        if let Some(slot) = scopes.borrow_mut().last_mut()
            && slot.is_none()
        {
            *slot = Some(RaisedError {
                class: class.to_owned(),
                message: message.to_owned(),
            });
        }
    });
    Value::None
}
