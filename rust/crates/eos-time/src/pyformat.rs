//! `str.format(**kwargs)` of CPython 3.13 (`Objects/stringlib/unicode_format.h`) for
//! keyword arguments that are `int` or `str`, with the format-specification
//! mini-language of `int.__format__` and `str.__format__`.
//!
//! Float presentation types of `int` (`e f g %`), attribute and index lookups in field
//! names, and `!a` conversion are not ported (`NotImplementedError`).

use crate::error::{Kind, PyError, PyResult};
use crate::pystr;

/// A keyword argument.
#[derive(Clone, Debug)]
pub enum Arg {
    /// An `int`.
    Int(i128),
    /// A `str`.
    Str(String),
}

fn not_ported(what: &str) -> PyError {
    PyError::new(
        Kind::NotImplementedError,
        format!("str.format: {what} is not ported"),
    )
}

/// `fmt.format(**kwargs)`.
///
/// # Errors
///
/// `ValueError`, `KeyError` and `IndexError` as `str.format` raises them.
pub fn format(fmt: &str, kwargs: &[(&str, Arg)]) -> PyResult<String> {
    let chars: Vec<char> = fmt.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut auto_index = 0usize;
    while i < chars.len() {
        let c = chars[i];
        if c == '{' {
            if chars.get(i + 1) == Some(&'{') {
                out.push('{');
                i += 2;
                continue;
            }
            // The field runs to the matching '}' (braces nest in the format spec).
            let mut depth = 1;
            let mut j = i + 1;
            while j < chars.len() {
                match chars[j] {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
            if j >= chars.len() {
                return Err(PyError::value("expected '}' before end of string"));
            }
            let field: String = chars[i + 1..j].iter().collect();
            out.push_str(&render_field(&field, kwargs, &mut auto_index)?);
            i = j + 1;
        } else if c == '}' {
            if chars.get(i + 1) == Some(&'}') {
                out.push('}');
                i += 2;
                continue;
            }
            return Err(PyError::value("Single '}' encountered in format string"));
        } else {
            out.push(c);
            i += 1;
        }
    }
    Ok(out)
}

fn lookup(name: &str, kwargs: &[(&str, Arg)], auto_index: &mut usize) -> PyResult<Arg> {
    if name.contains('.') || name.contains('[') {
        return Err(not_ported("attribute or index lookup"));
    }
    if name.is_empty() {
        let index = *auto_index;
        *auto_index += 1;
        return Err(PyError::new(
            Kind::IndexError,
            format!("Replacement index {index} out of range for positional args tuple"),
        ));
    }
    if name.chars().all(|c| c.is_ascii_digit()) {
        return Err(PyError::new(
            Kind::IndexError,
            format!("Replacement index {name} out of range for positional args tuple"),
        ));
    }
    kwargs
        .iter()
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.clone())
        .ok_or_else(|| PyError::key(Kind::KeyError, name))
}

fn render_field(field: &str, kwargs: &[(&str, Arg)], auto_index: &mut usize) -> PyResult<String> {
    // field_name[!conversion][:format_spec]; the name ends at the first '!' or ':'.
    let name_end = field.find(['!', ':']).unwrap_or(field.len());
    let name = &field[..name_end];
    let rest = &field[name_end..];
    let (conversion, spec) = if let Some(r) = rest.strip_prefix('!') {
        let mut it = r.chars();
        let conv = it.next();
        let after: String = it.collect();
        let spec = if after.is_empty() {
            String::new()
        } else if let Some(s) = after.strip_prefix(':') {
            s.to_owned()
        } else {
            return Err(PyError::value("expected ':' after conversion specifier"));
        };
        match conv {
            None => {
                return Err(PyError::value(
                    "end of string while looking for conversion specifier",
                ));
            }
            Some(c) => (Some(c), spec),
        }
    } else if let Some(s) = rest.strip_prefix(':') {
        (None, s.to_owned())
    } else {
        (None, String::new())
    };
    let mut value = lookup(name, kwargs, auto_index)?;
    match conversion {
        None => {}
        Some('s') => {
            if let Arg::Int(v) = value {
                value = Arg::Str(v.to_string());
            }
        }
        Some('r') => {
            value = Arg::Str(match &value {
                Arg::Int(v) => v.to_string(),
                Arg::Str(s) => pystr::repr(s),
            });
        }
        Some('a') => return Err(not_ported("!a")),
        Some(c) => return Err(PyError::value(format!("Unknown conversion specifier {c}"))),
    }
    // Nested fields in the spec.
    let spec = if spec.contains('{') {
        format(&spec, kwargs)?
    } else {
        spec
    };
    format_value(&value, &spec)
}

struct Spec {
    fill: char,
    align: Option<char>,
    sign: Option<char>,
    alternate: bool,
    zero: bool,
    width: usize,
    grouping: Option<char>,
    precision: Option<usize>,
    kind: Option<char>,
}

fn parse_spec(spec: &str, type_name: &str) -> PyResult<Spec> {
    let c: Vec<char> = spec.chars().collect();
    let mut i = 0;
    let mut s = Spec {
        fill: ' ',
        align: None,
        sign: None,
        alternate: false,
        zero: false,
        width: 0,
        grouping: None,
        precision: None,
        kind: None,
    };
    let is_align = |ch: char| matches!(ch, '<' | '>' | '=' | '^');
    if c.len() >= 2 && is_align(c[1]) {
        s.fill = c[0];
        s.align = Some(c[1]);
        i = 2;
    } else if !c.is_empty() && is_align(c[0]) {
        s.align = Some(c[0]);
        i = 1;
    }
    if i < c.len() && matches!(c[i], '+' | '-' | ' ') {
        s.sign = Some(c[i]);
        i += 1;
    }
    if i < c.len() && c[i] == 'z' {
        return Err(not_ported("'z' option"));
    }
    if i < c.len() && c[i] == '#' {
        s.alternate = true;
        i += 1;
    }
    if i < c.len() && c[i] == '0' {
        s.zero = true;
        if s.align.is_none() {
            s.fill = '0';
            s.align = Some('=');
        }
        i += 1;
    }
    let start = i;
    while i < c.len() && c[i].is_ascii_digit() {
        i += 1;
    }
    if i > start {
        let w: String = c[start..i].iter().collect();
        s.width = w
            .parse()
            .map_err(|_| PyError::value("Too many decimal digits in format string"))?;
    }
    if i < c.len() && (c[i] == ',' || c[i] == '_') {
        s.grouping = Some(c[i]);
        i += 1;
    }
    if i < c.len() && c[i] == '.' {
        i += 1;
        let start = i;
        while i < c.len() && c[i].is_ascii_digit() {
            i += 1;
        }
        if i == start {
            return Err(PyError::value("Format specifier missing precision"));
        }
        let p: String = c[start..i].iter().collect();
        s.precision = Some(
            p.parse()
                .map_err(|_| PyError::value("Too many decimal digits in format string"))?,
        );
    }
    if c.len() - i > 1 {
        return Err(PyError::value(format!(
            "Invalid format specifier '{spec}' for object of type '{type_name}'"
        )));
    }
    if i < c.len() {
        s.kind = Some(c[i]);
    }
    Ok(s)
}

fn pad(body: &str, prefix: &str, s: &Spec, default_align: char) -> String {
    let len = pystr::len(body) + pystr::len(prefix);
    if s.width <= len {
        return format!("{prefix}{body}");
    }
    let n = s.width - len;
    let fill = |k: usize| std::iter::repeat_n(s.fill, k).collect::<String>();
    match s.align.unwrap_or(default_align) {
        '<' => format!("{prefix}{body}{}", fill(n)),
        '>' => format!("{}{prefix}{body}", fill(n)),
        '^' => format!("{}{prefix}{body}{}", fill(n / 2), fill(n - n / 2)),
        _ => format!("{prefix}{}{body}", fill(n)),
    }
}

fn group(digits: &str, sep: char, every: usize) -> String {
    let chars: Vec<char> = digits.chars().collect();
    let mut out = String::new();
    for (k, ch) in chars.iter().enumerate() {
        if k > 0 && (chars.len() - k).is_multiple_of(every) {
            out.push(sep);
        }
        out.push(*ch);
    }
    out
}

fn format_value(value: &Arg, spec: &str) -> PyResult<String> {
    if spec.is_empty() {
        return Ok(match value {
            Arg::Int(v) => v.to_string(),
            Arg::Str(s) => s.clone(),
        });
    }
    let s = parse_spec(
        spec,
        if matches!(value, Arg::Int(_)) {
            "int"
        } else {
            "str"
        },
    )?;
    match value {
        Arg::Str(text) => {
            if let Some(k) = s.kind.filter(|&k| k != 's') {
                return Err(PyError::value(format!(
                    "Unknown format code '{k}' for object of type 'str'"
                )));
            }
            if s.sign.is_some() {
                return Err(PyError::value(
                    "Sign not allowed in string format specifier",
                ));
            }
            if s.alternate {
                return Err(PyError::value(
                    "Alternate form (#) not allowed in string format specifier",
                ));
            }
            if s.align == Some('=') {
                return Err(PyError::value(
                    "'=' alignment not allowed in string format specifier",
                ));
            }
            if s.grouping.is_some() {
                return Err(PyError::value(format!(
                    "Cannot specify '{}' with 's'.",
                    s.grouping.unwrap_or(',')
                )));
            }
            let body = match s.precision {
                Some(p) => pystr::slice(text, None, Some(p as isize)),
                None => text.clone(),
            };
            Ok(pad(&body, "", &s, '<'))
        }
        Arg::Int(v) => {
            if s.precision.is_some()
                && matches!(s.kind, None | Some('d' | 'b' | 'o' | 'x' | 'X' | 'c' | 'n'))
            {
                return Err(PyError::value(
                    "Precision not allowed in integer format specifier",
                ));
            }
            let (radix, every, prefix_alt) = match s.kind {
                None | Some('d') | Some('n') => (10, 3, ""),
                Some('x') => (16, 4, "0x"),
                Some('X') => (16, 4, "0X"),
                Some('o') => (8, 4, "0o"),
                Some('b') => (2, 4, "0b"),
                Some('e' | 'E' | 'f' | 'F' | 'g' | 'G' | '%') => {
                    return Err(not_ported("float presentation of int"));
                }
                Some('c') => return Err(not_ported("'c' presentation")),
                Some(k) => {
                    return Err(PyError::value(format!(
                        "Unknown format code '{k}' for object of type 'int'"
                    )));
                }
            };
            let magnitude = v.unsigned_abs();
            let mut digits = match radix {
                16 => format!("{magnitude:x}"),
                8 => format!("{magnitude:o}"),
                2 => format!("{magnitude:b}"),
                _ => magnitude.to_string(),
            };
            if s.kind == Some('X') {
                digits = digits.to_uppercase();
            }
            if let Some(g) = s.grouping {
                if radix != 10 && g == ',' {
                    return Err(PyError::value(format!(
                        "Cannot specify ',' with '{}'.",
                        s.kind.unwrap_or('d')
                    )));
                }
                digits = group(&digits, g, every);
            }
            let sign = if *v < 0 {
                "-"
            } else {
                match s.sign {
                    Some('+') => "+",
                    Some(' ') => " ",
                    _ => "",
                }
            };
            let prefix = format!("{sign}{}", if s.alternate { prefix_alt } else { "" });
            Ok(pad(&digits, &prefix, &s, '>'))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_python() {
        let kw = [("S", Arg::Int(300)), ("f", Arg::Str("5 minutes".into()))];
        assert_eq!(
            format("{S} {f}", &kw).ok().as_deref(),
            Some("300 5 minutes")
        );
        assert_eq!(
            format("{S:>5}|{S:05}|{S:,}|{S:x}", &kw).ok().as_deref(),
            Some("  300|00300|300|12c")
        );
        assert_eq!(format("{{S}}", &kw).ok().as_deref(), Some("{S}"));
        assert_eq!(
            format("{x}", &kw).map_err(|e| e.message),
            Err("'x'".to_owned())
        );
    }
}
