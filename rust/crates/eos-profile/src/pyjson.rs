//! `json.dumps(obj, indent=indent, default=str)` of Python 3.13, for the values that
//! `model_dump()` returns.
//!
//! `PydanticBaseModel.model_dump_json` of `core/pydantic.py` dumps a document this way
//! (not with pydantic's serializer), and the store writes that text to disk. The rules:
//!
//! - `ensure_ascii`: `"` and `\` escaped, `\n \r \t \b \f` by name, every other code point
//!   below 0x20 or above 0x7e as `\u00XX` (lowercase hex), code points above 0xFFFF as a
//!   surrogate pair.
//! - floats by `float.__repr__`, `NaN`, `Infinity`, `-Infinity`; ints by `int.__repr__`;
//!   `true`, `false`, `null`.
//! - members of a `str` enum are strings with their value, of an `int` enum their int,
//!   of a plain enum `str(member)`.
//! - with an indent, items on their own lines, separated by `,`, keys by `: `; empty lists
//!   and dicts are `[]` and `{}`. Without one, separators `, ` and `: ` on one line.
//! - anything else is `str(value)` as a string (`default=str`).

use std::fmt::Write as _;

use eos_numeric::pyfmt::float_repr;
use eos_pydantic::value::{EnumKind, Value};

use crate::Error;

/// `json.dumps(value, indent=indent, default=str)`.
///
/// # Errors
///
/// `TypeError` `keys must be str, int, float, bool or None, not {type}` for a dict key of
/// another type.
pub fn dumps(value: &Value, indent: Option<usize>) -> Result<String, Error> {
    let mut out = String::new();
    encode(value, indent, 0, &mut out)?;
    Ok(out)
}

/// The JSON text of a float: its `repr`, or the names of the non-finite values.
fn float_text(value: f64) -> String {
    if value.is_nan() {
        "NaN".into()
    } else if value == f64::INFINITY {
        "Infinity".into()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".into()
    } else {
        float_repr(value)
    }
}

/// `encode_basestring_ascii`: a str as a JSON string of ASCII characters.
pub fn encode_string(text: &str, out: &mut String) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut units = [0_u16; 2];
                for unit in c.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
        }
    }
    out.push('"');
}

/// The line break and indentation of a nesting level, or `None` without an indent.
fn newline(indent: Option<usize>, level: usize) -> Option<String> {
    indent.map(|width| format!("\n{}", " ".repeat(width * level)))
}

/// A dict key as JSON text: strings as they are, other scalars converted.
fn key_text(key: &Value) -> Result<String, Error> {
    match key {
        Value::Str(text) => Ok(text.clone()),
        Value::Enum(member)
            if matches!(member.class.kind, EnumKind::StrEnum | EnumKind::StrMixin) =>
        {
            Ok(key.as_str_like().unwrap_or_default().to_owned())
        }
        Value::Float(value) => Ok(float_text(*value)),
        Value::Bool(flag) => Ok(if *flag { "true" } else { "false" }.into()),
        Value::Int(_) => Ok(key.repr()),
        Value::None => Ok("null".into()),
        other => Err(Error::type_error(format!(
            "keys must be str, int, float, bool or None, not {}",
            other.type_name()
        ))),
    }
}

/// Encodes the items of a list or dict with the separators of `indent`.
fn encode_items<'a, I>(
    items: I,
    (open, close): (char, char),
    indent: Option<usize>,
    level: usize,
    out: &mut String,
) -> Result<(), Error>
where
    I: ExactSizeIterator<Item = (Option<&'a Value>, &'a Value)>,
{
    if items.len() == 0 {
        out.push(open);
        out.push(close);
        return Ok(());
    }
    out.push(open);
    let inner = newline(indent, level + 1);
    let separator = if indent.is_some() { "," } else { ", " };
    for (index, (key, value)) in items.enumerate() {
        if index > 0 {
            out.push_str(separator);
        }
        if let Some(inner) = &inner {
            out.push_str(inner);
        }
        if let Some(key) = key {
            encode_string(&key_text(key)?, out);
            out.push_str(": ");
        }
        encode(value, indent, level + 1, out)?;
    }
    if let Some(outer) = newline(indent, level) {
        out.push_str(&outer);
    }
    out.push(close);
    Ok(())
}

fn encode(
    value: &Value,
    indent: Option<usize>,
    level: usize,
    out: &mut String,
) -> Result<(), Error> {
    match value {
        Value::None => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Int(_) => out.push_str(&value.repr()),
        Value::Float(float) => out.push_str(&float_text(*float)),
        Value::Str(text) => encode_string(text, out),
        Value::List(items) | Value::Tuple(items) => {
            encode_items(
                items.iter().map(|item| (None, item)),
                ('[', ']'),
                indent,
                level,
                out,
            )?;
        }
        Value::Dict(dict) => {
            encode_items(
                dict.iter().map(|(k, v)| (Some(k), v)),
                ('{', '}'),
                indent,
                level,
                out,
            )?;
        }
        Value::Enum(member) => match member.class.kind {
            EnumKind::StrEnum | EnumKind::StrMixin => {
                encode_string(value.as_str_like().unwrap_or_default(), out);
            }
            EnumKind::IntMixin => encode(member.value(), indent, level, out)?,
            EnumKind::Plain => encode_string(&value.str(), out),
        },
        other => encode_string(&other.str(), out),
    }
    Ok(())
}
