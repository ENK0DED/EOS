//! The exceptions of the configuration as one type: a `ValidationError` with its line
//! errors, or another exception by its class and `str(exception)`.
//!
//! The detailed nested setter exposes the original validation errors to REST.

use eos_pydantic::validate::FnError;
use eos_pydantic::value::PyErrorValue;

/// An exception of the configuration (`eos_pydantic::model::Error`).
pub type Error = eos_pydantic::model::Error;

/// The exception `class(message)`.
#[must_use]
pub fn raised(class: &str, message: impl Into<String>) -> Error {
    Error::Raised(PyErrorValue {
        class: class.to_owned(),
        message: message.into(),
    })
}

/// `ValueError(message)`.
#[must_use]
pub fn value_error(message: impl Into<String>) -> Error {
    raised("ValueError", message)
}

/// The class of an error (`ValidationError` for a validation).
#[must_use]
pub fn class_of(error: &Error) -> &str {
    match error {
        Error::Validation(_) => "ValidationError",
        Error::Raised(error) => &error.class,
    }
}

/// An error of `eos-coremodel`.
#[must_use]
pub fn from_core(error: &eos_coremodel::error::PyError) -> Error {
    raised(error.class, error.message.clone())
}

/// An error of `eos-settings`: its `ValidationError` and the exceptions of validators as
/// they are, the others by class and text.
#[must_use]
pub fn from_settings(error: eos_settings::exceptions::Error) -> Error {
    match error {
        eos_settings::exceptions::Error::Validation(error) => Error::Validation(error),
        eos_settings::exceptions::Error::Raised(error) => Error::Raised(error),
        other => Error::Raised(crate::general::settings_error(&other)),
    }
}

/// An error of `formersettings`.
#[must_use]
pub fn from_former(error: eos_devsettings::formersettings::FormerError) -> Error {
    raised(&error.class, error.message)
}

/// What a function written as validator raises when it is called directly: `ValueError`
/// and `AssertionError` by their message, a `ValidationError` of its line errors, the
/// other exceptions as they are.
#[must_use]
pub fn from_fn(error: FnError, title: &str) -> Error {
    match error {
        FnError::Value(message) => value_error(message),
        FnError::Assertion(message) => raised("AssertionError", message),
        FnError::Other(error) => Error::Raised(error),
        FnError::Validation(errors) => Error::Validation(eos_pydantic::errors::ValidationError {
            title: title.to_owned(),
            input_type: eos_pydantic::errors::InputType::Python,
            errors,
        }),
        FnError::Custom { message, .. } => raised("PydanticCustomError", message),
        FnError::Known(_) => raised("PydanticKnownError", "a known error of pydantic-core"),
    }
}

/// An error of `eos-time`.
#[must_use]
pub fn from_time(error: &eos_time::error::PyError) -> Error {
    Error::Raised(crate::general::time_error(error))
}

/// The `OSError` of a file operation, with its errno and the file name, as Python prints
/// it (`[Errno 2] No such file or directory: 'name'`).
#[must_use]
pub fn os_error(error: &std::io::Error, shown: &str) -> Error {
    from_settings(eos_settings::fs::os_error(
        error,
        std::ffi::OsStr::new(shown),
    ))
}

/// The `OSError` of a file operation whose message names no file.
#[must_use]
pub fn os_error_unnamed(error: &std::io::Error) -> Error {
    from_settings(eos_settings::fs::os_error_unnamed(error))
}

/// The `OSError` of a file operation on two files (`shutil.copy2`, `os.replace`):
/// `[Errno 13] Permission denied: 'src' -> 'dst'`.
#[must_use]
pub fn os_error2(error: &std::io::Error, source: &str, target: &str) -> Error {
    match from_settings(eos_settings::fs::os_error_unnamed(error)) {
        Error::Raised(mut raised) => {
            raised.message = format!(
                "{}: {} -> {}",
                raised.message,
                eos_time::pystr::repr(source),
                eos_time::pystr::repr(target)
            );
            Error::Raised(raised)
        }
        other @ Error::Validation(_) => other,
    }
}

/// Whether an error is a `ValueError`: the class itself or one of its subclasses that the
/// configuration raises.
#[must_use]
pub fn is_value_error(error: &Error) -> bool {
    matches!(
        class_of(error),
        "ValueError"
            | "ValidationError"
            | "MigrationError"
            | "SettingsError"
            | "ThermalReferenceError"
            | "JSONDecodeError"
            | "UnicodeError"
            | "UnicodeDecodeError"
            | "UnicodeEncodeError"
    )
}

/// An item of the location of a validation error, as `str` gives it.
#[must_use]
pub fn loc_text(item: &eos_pydantic::errors::LocItem) -> String {
    match item {
        eos_pydantic::errors::LocItem::Str(name) => name.clone(),
        eos_pydantic::errors::LocItem::Int(index) => index.to_string(),
    }
}

/// `"; ".join(f"{loc}: {msg}")` of a validation error, without the values: one may be a
/// credential.
#[must_use]
pub fn validation_text(error: &eos_pydantic::errors::ValidationError, separator: &str) -> String {
    error
        .errors
        .iter()
        .map(|line| {
            let at: Vec<String> = line.loc.iter().map(loc_text).collect();
            format!("{}: {}", at.join("."), line.kind.message(error.input_type))
        })
        .collect::<Vec<_>>()
        .join(separator)
}

/// The text of an error for the log: a validation error without the values.
#[must_use]
pub fn text_without_values(error: &Error) -> String {
    match error {
        Error::Validation(validation) => validation_text(validation, "; "),
        Error::Raised(raised) => raised.message.clone(),
    }
}
