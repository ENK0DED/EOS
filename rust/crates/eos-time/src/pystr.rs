//! Python's string predicates and number conversions, as CPython 3.13 computes them.
//!
//! The reference tests characters with `str.isdigit`, `str.isspace` and `str.isalpha` and
//! converts with `int(str)` and `float(str)`. These follow Python's Unicode definitions,
//! which differ from Rust's `char` methods: `"\x1c".isspace()` is true, `"²".isdigit()` is
//! true, `int("٢")` is 2, `float("1_0")` is 10.0. The tables come from Python itself
//! (`tools/generate.py`).

use crate::error::{PyError, PyResult};
use crate::unicode_tables::{ALPHA, DECIMAL_ZEROS, DIGIT, SPACE};

fn in_table(table: &[(u32, u32)], c: char) -> bool {
    let code = u32::from(c);
    table
        .binary_search_by(|&(start, end)| {
            if end < code {
                std::cmp::Ordering::Less
            } else if start > code {
                std::cmp::Ordering::Greater
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

/// `c.isspace()`.
pub fn is_space(c: char) -> bool {
    in_table(SPACE, c)
}

/// `c.isdigit()`.
pub fn is_digit(c: char) -> bool {
    in_table(DIGIT, c)
}

/// `c.isalpha()`.
pub fn is_alpha(c: char) -> bool {
    in_table(ALPHA, c)
}

/// The value of a decimal digit (`unicodedata.decimal(c)`), None for other characters.
pub fn decimal_value(c: char) -> Option<u32> {
    let code = u32::from(c);
    let index = DECIMAL_ZEROS.partition_point(|&zero| zero <= code);
    if index == 0 {
        return None;
    }
    let zero = DECIMAL_ZEROS[index - 1];
    (code - zero < 10).then_some(code - zero)
}

/// `s.isdigit()`: not empty and every character a digit.
pub fn str_is_digit(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_digit)
}

/// `s.isalpha()`.
pub fn str_is_alpha(s: &str) -> bool {
    !s.is_empty() && s.chars().all(is_alpha)
}

/// `s.strip()`.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `s.upper()`.
pub fn upper(s: &str) -> String {
    s.to_uppercase()
}

/// `s.lower()`.
pub fn lower(s: &str) -> String {
    s.to_lowercase()
}

/// Python's string length (code points).
pub fn len(s: &str) -> usize {
    s.chars().count()
}

/// `s[start:end]` by code points, with Python's clamping of the bounds.
pub fn slice(s: &str, start: Option<isize>, end: Option<isize>) -> String {
    let chars: Vec<char> = s.chars().collect();
    let n = chars.len() as isize;
    let clamp = |i: isize| -> usize {
        let i = if i < 0 { (i + n).max(0) } else { i.min(n) };
        i as usize
    };
    let a = clamp(start.unwrap_or(0));
    let b = clamp(end.unwrap_or(n));
    if a >= b {
        String::new()
    } else {
        chars[a..b].iter().collect()
    }
}

/// `s.ljust(width, fill)` by code points.
pub fn ljust(s: &str, width: usize, fill: char) -> String {
    let mut out = s.to_string();
    for _ in len(s)..width {
        out.push(fill);
    }
    out
}

/// Value of `int(s)`: saturated to `i128` (the reference only compares such values with
/// the C `int` limits).
fn saturating_digits(digits: &[u32], negative: bool) -> i128 {
    let mut value: i128 = 0;
    for &d in digits {
        value = value.saturating_mul(10).saturating_add(i128::from(d));
    }
    if negative { -value } else { value }
}

/// `int(s)` (base 10). Big values saturate at the limits of `i128`.
///
/// # Errors
///
/// `ValueError: invalid literal for int() with base 10: '...'` as Python raises it.
pub fn int(s: &str) -> PyResult<i128> {
    let error = || {
        PyError::value(format!(
            "invalid literal for int() with base 10: {}",
            repr(s)
        ))
    };
    let body = strip(s);
    let (negative, body) = match body.chars().next() {
        Some('-') => (true, &body[1..]),
        Some('+') => (false, &body[1..]),
        _ => (false, body),
    };
    let mut digits = Vec::new();
    let mut last_underscore = true; // no leading underscore
    for c in body.chars() {
        if c == '_' {
            if last_underscore {
                return Err(error());
            }
            last_underscore = true;
            continue;
        }
        match decimal_value(c) {
            Some(d) => digits.push(d),
            None => return Err(error()),
        }
        last_underscore = false;
    }
    if digits.is_empty() || last_underscore {
        return Err(error());
    }
    Ok(saturating_digits(&digits, negative))
}

/// `float(s)` of a string.
///
/// Python strips whitespace, turns Unicode decimal digits into ASCII, accepts single
/// underscores between digits, then parses the text correctly rounded (as Rust does).
///
/// # Errors
///
/// `ValueError: could not convert string to float: '...'`.
pub fn float(s: &str) -> PyResult<f64> {
    let error = || PyError::value(format!("could not convert string to float: {}", repr(s)));
    let body = strip(s);
    let mut ascii = String::with_capacity(body.len());
    for c in body.chars() {
        if c.is_ascii() {
            ascii.push(c);
        } else if let Some(d) = decimal_value(c) {
            ascii.push(char::from(b'0' + d as u8));
        } else if is_space(c) {
            ascii.push(' ');
        } else {
            return Err(error());
        }
    }
    // Underscores are allowed only between digits.
    let bytes = ascii.as_bytes();
    let mut cleaned = String::with_capacity(ascii.len());
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'_' {
            let before = i > 0 && bytes[i - 1].is_ascii_digit();
            let after = i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit();
            if !(before && after) {
                return Err(error());
            }
            continue;
        }
        cleaned.push(char::from(b));
    }
    if cleaned.is_empty() || cleaned.contains(' ') {
        return Err(error());
    }
    let lowered = cleaned.to_ascii_lowercase();
    let unsigned = lowered.trim_start_matches(['+', '-']);
    if lowered.len() - unsigned.len() > 1 {
        return Err(error());
    }
    // Rust accepts the same words as Python ("inf", "infinity", "nan", any case, signed);
    // it also accepts nothing Python rejects among decimal forms.
    match unsigned {
        "inf" | "infinity" | "nan" => {}
        _ => {
            if !unsigned
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'+' | b'-'))
            {
                return Err(error());
            }
        }
    }
    cleaned.parse::<f64>().map_err(|_| error())
}

/// `repr(x)` of a float.
pub fn float_repr(x: f64) -> String {
    if x.is_nan() {
        return "nan".to_string();
    }
    if x.is_infinite() {
        return if x > 0.0 {
            "inf".to_string()
        } else {
            "-inf".to_string()
        };
    }
    let sci = format!("{x:e}");
    let (mantissa, exponent) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let negative = mantissa.starts_with('-');
    let digits: String = mantissa.chars().filter(|c| c.is_ascii_digit()).collect();
    let sign = if negative { "-" } else { "" };
    if (-4..16).contains(&exponent) {
        let point = exponent + 1; // digits before the decimal point
        let text = if point <= 0 {
            format!("0.{}{}", "0".repeat((-point) as usize), digits)
        } else if point as usize >= digits.len() {
            format!("{}{}.0", digits, "0".repeat(point as usize - digits.len()))
        } else {
            format!(
                "{}.{}",
                &digits[..point as usize],
                &digits[point as usize..]
            )
        };
        format!("{sign}{text}")
    } else {
        let mantissa = if digits.len() == 1 {
            digits
        } else {
            format!("{}.{}", &digits[..1], &digits[1..])
        };
        let exp_sign = if exponent < 0 { '-' } else { '+' };
        format!("{sign}{mantissa}e{exp_sign}{:02}", exponent.abs())
    }
}

/// `repr(s)` of a string: quotes chosen as Python chooses them, ASCII control characters
/// escaped. Characters outside ASCII are kept (Python escapes the non-printable ones).
pub fn repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c if (0x80..0xa0).contains(&(c as u32)) => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_repr_like_python() {
        let cases = [
            (1e16, "1e+16"),
            (1e15, "1000000000000000.0"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1.5, "1.5"),
            (-0.0, "-0.0"),
            (123456789012345678.0, "1.2345678901234568e+17"),
            (5e-324, "5e-324"),
            (40.7128, "40.7128"),
        ];
        for (x, text) in cases {
            assert_eq!(float_repr(x), text);
        }
    }

    #[test]
    fn numbers_like_python() {
        assert_eq!(int(" 1_0 "), Ok(10));
        assert_eq!(int("\u{0662}"), Ok(2));
        assert!(int("1__0").is_err());
        assert_eq!(float("1_000.5"), Ok(1000.5));
        assert!(float("1_").is_err());
        assert!(float("1 0").is_err());
        assert!(float("0x10").is_err());
        assert_eq!(float(" -Infinity "), Ok(f64::NEG_INFINITY));
        assert!(is_space('\u{1c}'));
        assert!(is_digit('²'));
        assert_eq!(decimal_value('²'), None);
    }
}
