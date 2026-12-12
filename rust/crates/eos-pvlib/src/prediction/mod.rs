//! What the call sites of pvlib in `src/akkudoktoreos/prediction` compute, from plain
//! inputs to plain outputs.
//!
//! The provider classes themselves (configuration, HTTP, caching, the data frames) are not
//! part of this crate. Each function names the statements it stands for.

pub mod pvakkuadapt;
pub mod pvakkuadaptresponse;
pub mod pvforecastakkudoktorlocal;
pub mod pvforecastpvlib;
pub mod weatherabc;

/// Returns `repr(text)` of a Python string, as exception messages hold it.
#[must_use]
pub fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut repr = String::with_capacity(text.len() + 2);
    repr.push(quote);
    for character in text.chars() {
        match character {
            '\\' => repr.push_str("\\\\"),
            '\n' => repr.push_str("\\n"),
            '\r' => repr.push_str("\\r"),
            '\t' => repr.push_str("\\t"),
            other if other == quote => {
                repr.push('\\');
                repr.push(other);
            }
            other if (other as u32) < 0x20 || other as u32 == 0x7f => {
                repr.push_str(&format!("\\x{:02x}", other as u32));
            }
            other => repr.push(other),
        }
    }
    repr.push(quote);
    repr
}

/// Returns `series.fillna(0.0).clip(lower=0.0)` for one element.
#[must_use]
pub fn fillna0_clip0(value: f64) -> f64 {
    if value.is_nan() || value < 0.0 {
        0.0
    } else {
        value
    }
}
