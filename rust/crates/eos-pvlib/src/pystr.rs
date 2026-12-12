//! Python's `float(str)` and `repr(str)` of Python 3.13, which the call sites of pvlib
//! use on names and settings and which the messages of their exceptions hold.
//!
//! Both depend on the Unicode database of the Python version: the tables in
//! [`tables`] are generated from the reference interpreter by `parity/unicodetables.py`.
//! A Rust string cannot hold a lone surrogate, which a Python string can; such strings
//! are not supported.

mod tables;

/// The `ValueError` of `float(text)`: the text is not a number.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FloatError(pub String);

impl std::fmt::Display for FloatError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "could not convert string to float: {}",
            repr(&self.0)
        )
    }
}

impl std::error::Error for FloatError {}

/// Returns the value of a decimal digit from U+0080 on, `Py_UNICODE_TODECIMAL`.
fn decimal(character: char) -> Option<u8> {
    let code = u32::from(character);
    let run = tables::DECIMALS.partition_point(|&(_, last, _)| last < code);
    let &(first, last, value) = tables::DECIMALS.get(run)?;
    if (first..=last).contains(&code) {
        let offset = u8::try_from(code - first).expect("a run has ten digits");
        Some(value + offset)
    } else {
        None
    }
}

/// Returns whether a character from U+0080 on is white space, `Py_UNICODE_ISSPACE`.
fn is_space(character: char) -> bool {
    tables::SPACES.binary_search(&u32::from(character)).is_ok()
}

/// Returns whether a character from U+007F on is printable, `Py_UNICODE_ISPRINTABLE`.
fn is_printable(character: char) -> bool {
    let code = u32::from(character);
    let run = tables::NOT_PRINTABLE.partition_point(|&(_, last)| last < code);
    !tables::NOT_PRINTABLE
        .get(run)
        .is_some_and(|&(first, _)| first <= code)
}

/// Returns whether a byte is white space for `Py_ISSPACE`: space, tab, line feed,
/// vertical tab, form feed, carriage return.
fn is_ascii_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// Returns the length of the number at the start of `bytes` as `_Py_dg_strtod` reads it:
/// an optional sign, digits with an optional decimal point (at least one digit), and an
/// optional exponent that counts only with at least one digit. 0 if there is no number.
fn number_length(bytes: &[u8]) -> usize {
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let mut position = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let whole = digits(position);
    position += whole;
    let mut fraction = 0;
    if bytes.get(position) == Some(&b'.') {
        fraction = digits(position + 1);
        position += 1 + fraction;
    }
    if whole == 0 && fraction == 0 {
        return 0;
    }
    if matches!(bytes.get(position), Some(b'e' | b'E')) {
        let mut exponent = position + 1;
        if matches!(bytes.get(exponent), Some(b'+' | b'-')) {
            exponent += 1;
        }
        let count = digits(exponent);
        if count > 0 {
            position = exponent + count;
        }
    }
    position
}

/// Returns the length and value of an infinity or a NaN at the start of `bytes` as
/// `_Py_parse_inf_or_nan` reads it: an optional sign, then `inf`, `infinity` or `nan` in
/// any case.
fn inf_or_nan(bytes: &[u8]) -> Option<(usize, f64)> {
    let negative = bytes.first() == Some(&b'-');
    let sign = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let rest = &bytes[sign..];
    let starts =
        |word: &[u8]| rest.len() >= word.len() && rest[..word.len()].eq_ignore_ascii_case(word);
    let (length, value) = if starts(b"infinity") {
        (8, f64::INFINITY)
    } else if starts(b"inf") {
        (3, f64::INFINITY)
    } else if starts(b"nan") {
        (3, f64::NAN)
    } else {
        return None;
    };
    Some((sign + length, if negative { -value } else { value }))
}

/// Returns `float(text)` of Python 3.13 for a string.
///
/// As CPython's `PyFloat_FromString`: Unicode decimal digits become ASCII digits and
/// Unicode white space becomes a space (`_PyUnicode_TransformDecimalAndSpaceToASCII`; any
/// other character from U+007F ends the text as an invalid one); underscores are removed
/// where each stands between two digits, and are an error anywhere else
/// (`_Py_string_to_number_with_underscores`); ASCII white space is stripped at both ends;
/// what remains must be a decimal number (`_Py_dg_strtod`, correctly rounded, infinite on
/// overflow) or an infinity or NaN with an optional sign. Hexadecimal is refused.
///
/// # Errors
///
/// The `ValueError` of Python for a text that is not a number.
pub fn float(text: &str) -> Result<f64, FloatError> {
    let invalid = || FloatError(text.to_owned());
    // _PyUnicode_TransformDecimalAndSpaceToASCII
    let mut ascii: Vec<u8> = Vec::with_capacity(text.len());
    for character in text.chars() {
        if u32::from(character) < 0x7f {
            ascii.push(u8::try_from(character).expect("an ASCII character"));
        } else if is_space(character) {
            ascii.push(b' ');
        } else if let Some(digit) = decimal(character) {
            ascii.push(b'0' + digit);
        } else {
            return Err(invalid());
        }
    }
    // No embedded NULs allowed.
    if ascii.contains(&0) {
        return Err(invalid());
    }
    // _Py_string_to_number_with_underscores
    if ascii.contains(&b'_') {
        let mut plain = Vec::with_capacity(ascii.len());
        let mut previous = 0_u8;
        for &byte in &ascii {
            if byte == b'_' {
                // Underscores are only allowed after digits.
                if !previous.is_ascii_digit() {
                    return Err(invalid());
                }
            } else {
                plain.push(byte);
                // Underscores are only allowed before digits.
                if previous == b'_' && !byte.is_ascii_digit() {
                    return Err(invalid());
                }
            }
            previous = byte;
        }
        // Underscores are not allowed at the end.
        if previous == b'_' {
            return Err(invalid());
        }
        ascii = plain;
    }
    // float_from_string_inner: strip leading and trailing whitespace.
    let start = ascii
        .iter()
        .position(|&byte| !is_ascii_space(byte))
        .ok_or_else(invalid)?;
    let end = ascii
        .iter()
        .rposition(|&byte| !is_ascii_space(byte))
        .map_or(start, |last| last + 1);
    let number = &ascii[start..end];
    // _PyOS_ascii_strtod: a decimal number, else an infinity or a NaN.
    let length = number_length(number);
    if length > 0 {
        if length != number.len() {
            return Err(invalid());
        }
        let digits = std::str::from_utf8(number).expect("ASCII");
        return digits.parse().map_err(|_| invalid());
    }
    match inf_or_nan(number) {
        Some((length, value)) if length == number.len() => Ok(value),
        _ => Err(invalid()),
    }
}

/// Returns `repr(text)` of Python 3.13 for a string.
///
/// The quotes are single quotes unless the text holds a single quote and no double one.
/// The quote and the backslash are escaped, tab, line feed and carriage return become
/// `\t`, `\n` and `\r`, the other ASCII control characters and DEL `\xNN`; a character
/// from U+0080 on that `str.isprintable()` refuses becomes `\xNN`, `\uNNNN` or
/// `\UNNNNNNNN` by its size; everything else, the space too, is copied.
#[must_use]
pub fn repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut repr = String::with_capacity(text.len() + 2);
    repr.push(quote);
    for character in text.chars() {
        let code = u32::from(character);
        match character {
            '\\' => repr.push_str("\\\\"),
            '\t' => repr.push_str("\\t"),
            '\n' => repr.push_str("\\n"),
            '\r' => repr.push_str("\\r"),
            other if other == quote => {
                repr.push('\\');
                repr.push(other);
            }
            _ if code < 0x20 || code == 0x7f => repr.push_str(&format!("\\x{code:02x}")),
            _ if code < 0x7f || is_printable(character) => repr.push(character),
            _ if code <= 0xff => repr.push_str(&format!("\\x{code:02x}")),
            _ if code <= 0xffff => repr.push_str(&format!("\\u{code:04x}")),
            _ => repr.push_str(&format!("\\U{code:08x}")),
        }
    }
    repr.push(quote);
    repr
}

#[cfg(test)]
mod tests {
    use super::{decimal, float, is_printable, is_space, repr};

    #[test]
    fn tables_answer_for_their_edges() {
        assert_eq!(decimal('٠'), Some(0));
        assert_eq!(decimal('٩'), Some(9));
        assert_eq!(decimal('４'), Some(4));
        assert_eq!(decimal('²'), None);
        assert!(is_space('\u{3000}'));
        assert!(!is_space('\u{200b}'));
        assert!(is_printable('é'));
        assert!(!is_printable('\u{200b}'));
    }

    #[test]
    fn float_and_repr_of_the_review() {
        // Values of Python 3.13.
        assert_eq!(float("４１０"), Ok(410.0));
        assert!(float("1_").is_err());
        assert!(float("1e_2").is_err());
        assert_eq!(float("\u{2003}410\u{2003}"), Ok(410.0));
        assert!(float("4\u{a0}10").is_err());
        assert_eq!(repr("A\u{200b}B"), "'A\\u200bB'");
        assert_eq!(repr("A\u{a0}B"), "'A\\xa0B'");
        assert_eq!(repr("~\u{7f}"), "'~\\x7f'");
    }
}
