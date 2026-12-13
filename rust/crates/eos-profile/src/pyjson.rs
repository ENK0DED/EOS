//! `json.dumps(obj, indent=indent, default=str)` of Python 3.13, for the values that
//! `model_dump()` returns.
//!
//! `PydanticBaseModel.model_dump_json` of `core/pydantic.py` dumps a document this way
//! (not with pydantic's serializer), and the store writes that text to disk. The rules:
//!
//! - `ensure_ascii`: `"` and `\` escaped, `\n \r \t \b \f` by name, every other code point
//!   below 0x20 or above 0x7e as `\u00XX` (lowercase hex), code points above 0xFFFF as a
//!   surrogate pair.
//! - floats by `float.__repr__`, `NaN`, `Infinity`, `-Infinity`; ints by `int.__repr__`,
//!   which refuses more than 4300 digits (`sys.get_int_max_str_digits()`); `true`,
//!   `false`, `null`.
//! - members of a `str` enum are strings with their value, of an `int` enum their int,
//!   of a plain enum `str(member)`; as dict keys the same, a plain enum refused.
//! - an indent beyond `isize::MAX` is `OverflowError` before anything is encoded.
//! - with an indent, items on their own lines, separated by `,`, keys by `: `; empty lists
//!   and dicts are `[]` and `{}`. Without one, separators `, ` and `: ` on one line.
//! - anything else is `str(value)` as a string (`default=str`).

use std::fmt::Write as _;

use eos_numeric::MEMORY_BOUND;
use eos_numeric::pyfmt::float_repr;
use eos_pydantic::value::{EnumKind, Int, Value};

use crate::Error;

/// `json.dumps(value, indent=indent, default=str)`.
///
/// `JSONEncoder.iterencode` computes `' ' * indent` before it encodes anything, so the
/// errors of the indent come first, also for a scalar.
///
/// # Errors
///
/// `OverflowError` `cannot fit 'int' into an index-sized integer` for an indent beyond
/// `isize::MAX`; `TypeError` `keys must be str, int, float, bool or None, not {type}` for a
/// dict key of another type; `ValueError` of an int of more than [`INT_MAX_STR_DIGITS`]
/// digits; `RecursionError` beyond [`MAX_NESTING`] nested containers. `Error::Undefined`
/// where the text of the indents would pass [`MEMORY_BOUND`] bytes (Python raises
/// `MemoryError` or not by its machine).
pub fn dumps(value: &Value, indent: Option<usize>) -> Result<String, Error> {
    if let Some(width) = indent {
        if isize::try_from(width).is_err() {
            return Err(Error::py(
                "OverflowError",
                "cannot fit 'int' into an index-sized integer",
            ));
        }
        within_memory(width)?;
    }
    let mut out = String::new();
    encode(value, indent, &mut out)?;
    Ok(out)
}

/// `Error::Undefined` for a text of more than [`MEMORY_BOUND`] bytes.
fn within_memory(bytes: usize) -> Result<(), Error> {
    if u64::try_from(bytes).map_or(true, |bytes| bytes > MEMORY_BOUND) {
        return Err(Error::Undefined(format!(
            "a JSON text of more than {MEMORY_BOUND} bytes of indentation ({bytes}), which \
             Python builds or refuses with MemoryError by its machine"
        )));
    }
    Ok(())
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
///
/// # Errors
///
/// `Error::Undefined` for an indentation beyond [`MEMORY_BOUND`] (see [`dumps`]).
fn newline(indent: Option<usize>, level: usize) -> Result<Option<String>, Error> {
    let Some(width) = indent else {
        return Ok(None);
    };
    let spaces = width.saturating_mul(level);
    within_memory(spaces)?;
    Ok(Some(format!("\n{}", " ".repeat(spaces))))
}

/// Appends an indentation to the text, within [`MEMORY_BOUND`] bytes in all.
fn push_indent(out: &mut String, indent: &str) -> Result<(), Error> {
    within_memory(out.len().saturating_add(indent.len()))?;
    out.push_str(indent);
    Ok(())
}

/// A dict key as JSON text: strings as they are, other scalars converted.
fn key_text(key: &Value) -> Result<String, Error> {
    match key {
        Value::Str(text) => Ok(text.clone()),
        Value::Enum(member) if member.class.kind.is_str() => {
            Ok(key.as_str_like().unwrap_or_default().to_owned())
        }
        // An int subclass by `int.__repr__`: the int of an int enum.
        Value::Enum(member) if member.class.kind.is_int() => key_text(member.value()),
        Value::Float(value) => Ok(float_text(*value)),
        Value::Bool(flag) => Ok(if *flag { "true" } else { "false" }.into()),
        Value::Int(int) => int_text(int),
        Value::None => Ok("null".into()),
        other => Err(Error::type_error(format!(
            "keys must be str, int, float, bool or None, not {}",
            other.type_name()
        ))),
    }
}

/// `sys.get_int_max_str_digits()` of Python 3.13 by default: `int.__repr__` refuses more
/// digits (the sign not counted).
pub const INT_MAX_STR_DIGITS: usize = 4300;

/// `int.__repr__(value)`.
///
/// # Errors
///
/// `ValueError` `Exceeds the limit (4300 digits) for integer string conversion; use
/// sys.set_int_max_str_digits() to increase the limit` for more than
/// [`INT_MAX_STR_DIGITS`] digits.
fn int_text(int: &Int) -> Result<String, Error> {
    let exceeds = || {
        Error::value(format!(
            "Exceeds the limit ({INT_MAX_STR_DIGITS} digits) for integer string conversion; \
             use sys.set_int_max_str_digits() to increase the limit"
        ))
    };
    match int {
        Int::Small(small) => Ok(small.to_string()),
        Int::Big(big) => {
            // 14301 bits and more make at least 4305 digits: refused without the text.
            if big.bits() > 14_300 {
                return Err(exceeds());
            }
            let text = big.to_string();
            if text.trim_start_matches('-').len() > INT_MAX_STR_DIGITS {
                return Err(exceeds());
            }
            Ok(text)
        }
    }
}

/// The containers `json.dumps` nests at most here: 9998 lists or dicts are encoded, 9999
/// raise `RecursionError: maximum recursion depth exceeded while encoding a JSON
/// object`. That is the bound of CPython 3.13 measured with `json.dumps` called from the
/// top level of a module; its own bound is the C recursion limit, of which the frames of
/// the caller take their share, so a caller deeper in the stack meets it earlier.
pub const MAX_NESTING: usize = 9998;

/// A list or dict being encoded: its items, the next one, its closing bracket, its level
/// and the line break of its items.
struct Frame<'a> {
    items: Vec<(Option<&'a Value>, &'a Value)>,
    next: usize,
    close: char,
    level: usize,
    inner: Option<String>,
}

/// Encodes `value` without recursion: a stack of the open containers.
fn encode(value: &Value, indent: Option<usize>, out: &mut String) -> Result<(), Error> {
    let separator = if indent.is_some() { "," } else { ", " };
    let mut stack: Vec<Frame<'_>> = Vec::new();
    open(value, indent, 0, out, &mut stack)?;
    while let Some(frame) = stack.last_mut() {
        if let Some(&(key, item)) = frame.items.get(frame.next) {
            if frame.next > 0 {
                out.push_str(separator);
            }
            frame.next += 1;
            if let Some(inner) = &frame.inner {
                push_indent(out, inner)?;
            }
            if let Some(key) = key {
                encode_string(&key_text(key)?, out);
                out.push_str(": ");
            }
            let level = frame.level.saturating_add(1);
            open(item, indent, level, out, &mut stack)?;
        } else {
            let level = frame.level;
            let close = frame.close;
            stack.pop();
            if let Some(outer) = newline(indent, level)? {
                push_indent(out, &outer)?;
            }
            out.push(close);
        }
    }
    Ok(())
}

/// Writes a scalar or an empty container, or opens a container on the stack.
///
/// # Errors
///
/// `RecursionError` beyond [`MAX_NESTING`] containers.
fn open<'a>(
    value: &'a Value,
    indent: Option<usize>,
    level: usize,
    out: &mut String,
    stack: &mut Vec<Frame<'a>>,
) -> Result<(), Error> {
    let (items, open, close): (Vec<(Option<&Value>, &Value)>, char, char) = match value {
        Value::List(items) | Value::Tuple(items) => {
            (items.iter().map(|item| (None, item)).collect(), '[', ']')
        }
        Value::Dict(dict) => (dict.iter().map(|(k, v)| (Some(k), v)).collect(), '{', '}'),
        Value::Enum(member) if member.class.kind.is_int() => {
            return open(member.value(), indent, level, out, stack);
        }
        scalar => return encode_scalar(scalar, out),
    };
    if stack.len() >= MAX_NESTING {
        // The C encoder enters `Py_EnterRecursiveCall(" while encoding a JSON object")`
        // for lists and dicts alike.
        return Err(Error::py(
            "RecursionError",
            "maximum recursion depth exceeded while encoding a JSON object",
        ));
    }
    out.push(open);
    if items.is_empty() {
        out.push(close);
        return Ok(());
    }
    let inner = newline(indent, level.saturating_add(1))?;
    stack.push(Frame {
        items,
        next: 0,
        close,
        level,
        inner,
    });
    Ok(())
}

/// Writes a value that is no list, dict or member of an int enum.
///
/// # Errors
///
/// The `ValueError` of an int of too many digits ([`int_text`]).
fn encode_scalar(value: &Value, out: &mut String) -> Result<(), Error> {
    match value {
        Value::None => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Int(int) => out.push_str(&int_text(int)?),
        Value::Float(float) => out.push_str(&float_text(*float)),
        Value::Str(text) => encode_string(text, out),
        Value::Enum(member) => match member.class.kind {
            EnumKind::StrEnum | EnumKind::StrMixin => {
                encode_string(value.as_str_like().unwrap_or_default(), out);
            }
            // An int enum is opened by `open`; its value is an int.
            EnumKind::IntMixin | EnumKind::IntEnum => return encode_scalar(member.value(), out),
            EnumKind::Plain => encode_string(&value.str(), out),
        },
        other => encode_string(&other.str(), out),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use eos_numeric::PyException as _;

    use super::*;

    /// A list of lists `depth` deep, built and dumped on a stack of 2 MiB (that of a test
    /// thread); the value is leaked, because dropping a `Value` still recurses (eos-pydantic
    /// part 2 made clone, eq and repr stack-safe, not drop).
    fn dumped_at_depth(depth: usize) -> Result<String, Error> {
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(move || {
                let mut value = Value::from(0_i64);
                for _ in 0..depth {
                    value = Value::List(vec![value]);
                }
                let text = dumps(&value, None);
                std::mem::forget(value);
                text
            })
            .map_err(|error| Error::Undefined(error.to_string()))?
            .join()
            .unwrap_or_else(|_| Err(Error::Undefined("the thread failed".into())))
    }

    #[test]
    fn nesting_takes_no_stack() {
        // The depths of the reference, not of the constant.
        let text = dumped_at_depth(9998).expect("9998 levels are encoded");
        let expected = format!("{}0{}", "[".repeat(9998), "]".repeat(9998));
        assert!(text == expected, "the text of 9998 nested lists");
        let error = dumped_at_depth(9999).expect_err("9999 levels are refused");
        assert_eq!(error.class_name(), "RecursionError");
        assert_eq!(
            error.to_string(),
            "maximum recursion depth exceeded while encoding a JSON object"
        );
    }
}
