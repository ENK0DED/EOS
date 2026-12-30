//! The text `_validate_data` of the providers makes of an answer with another schema.

use std::fmt::Write as _;

use eos_pydantic::errors::ValidationError;

/// Field, reason and type of every error of an answer.
#[must_use]
pub fn places(error: &ValidationError) -> String {
    let mut text = String::new();
    for line in &error.errors {
        let path: Vec<_> = line.loc.iter().map(ToString::to_string).collect();
        let _ = writeln!(
            text,
            "Field: {}\nError: {}\nType: {}",
            path.join(" -> "),
            line.kind.message(error.input_type),
            line.kind.type_name
        );
    }
    text
}
