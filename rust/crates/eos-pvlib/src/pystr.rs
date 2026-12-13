//! Python's `float(str)`, `repr(str)` and `str.lower()` of Python 3.13, which the call sites of pvlib
//! use on names and settings and which the messages of their exceptions hold.
//!
//! Both depend on the Unicode database of the Python version: the tables in
//! [`tables`] are generated from the reference interpreter by `parity/unicodetables.py`.
//! A Rust string cannot hold a lone surrogate, which a Python string can; such strings
//! are not supported.

mod tables;

use crate::decimal::correctly_rounded;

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

impl eos_numeric::PyException for FloatError {
    fn class_name(&self) -> &'static str {
        "ValueError"
    }
}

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

/// Returns whether a character is white space for `str.isspace()`, at which
/// `str.split()` splits: tab, line feed, vertical tab, form feed, carriage return, the
/// separators U+001C to U+001F, space, and the Unicode white space from U+0080 on.
#[must_use]
pub fn is_python_space(character: char) -> bool {
    matches!(character, '\t'..='\r' | '\u{1c}'..=' ')
        || (character >= '\u{80}' && is_space(character))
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

/// The most digits `_Py_dg_strtod` reads (`MAX_DIGITS`): of the mantissa from its first
/// digit that is not zero, and of the fraction.
const MAX_DIGITS: usize = 1_000_000_000;

/// The largest absolute exponent `_Py_dg_strtod` keeps (`MAX_ABS_EXP`); a larger one, or
/// one of more than 9 digits after leading zeros, becomes this one.
const MAX_ABS_EXP: i64 = 1_100_000_000;

/// Returns `_Py_dg_strtod` of a whole number that [`number_length`] accepted: the double
/// nearest to it, `None` (a `ValueError`) for more than `max_digits` digits of mantissa or
/// fraction ([`MAX_DIGITS`]; tests pass a small limit).
fn dg_strtod(number: &[u8], max_digits: usize) -> Option<f64> {
    let negative = number.first() == Some(&b'-');
    let rest = number
        .strip_prefix(b"-")
        .or_else(|| number.strip_prefix(b"+"))
        .unwrap_or(number);
    let digits = |bytes: &[u8]| {
        bytes
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    let integer = &rest[..digits(rest)];
    let mut rest = &rest[integer.len()..];
    let mut fraction: &[u8] = &[];
    if let Some(after) = rest.strip_prefix(b".") {
        fraction = &after[..digits(after)];
        rest = &after[fraction.len()..];
    }
    let leading = |bytes: &[u8]| bytes.iter().take_while(|&&byte| byte == b'0').count();
    let significant_integer = integer.len() - leading(integer);
    let ndigits = if significant_integer == 0 {
        fraction.len() - leading(fraction)
    } else {
        significant_integer + fraction.len()
    };
    if ndigits > max_digits || fraction.len() > max_digits {
        return None;
    }
    let mut exponent = 0;
    if let Some(after) = rest.strip_prefix(b"e").or_else(|| rest.strip_prefix(b"E")) {
        let exponent_negative = after.first() == Some(&b'-');
        let after = after
            .strip_prefix(b"-")
            .or_else(|| after.strip_prefix(b"+"))
            .unwrap_or(after);
        let all = &after[..digits(after)];
        let significant = &all[leading(all)..];
        let value = if significant.len() > 9 {
            MAX_ABS_EXP
        } else {
            significant
                .iter()
                .fold(0, |value, &digit| 10 * value + i64::from(digit - b'0'))
                .min(MAX_ABS_EXP)
        };
        exponent = if exponent_negative { -value } else { value };
    }
    Some(correctly_rounded(negative, integer, fraction, exponent))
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

/// Python's limit of digits for `int(str)` (`sys.int_info.default_max_str_digits`).
const MAX_STR_DIGITS: usize = 4300;

/// The exceptions of `int(text)` for a string, converted to a C `long` as numpy's cast
/// to int64 does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntError {
    /// `ValueError: invalid literal for int() with base 10: '...'` (the `repr` cut after
    /// 200 characters).
    Invalid(String),
    /// The `ValueError` of Python's limit of 4300 digits; the number of digits.
    Digits(usize),
    /// `OverflowError: Python int too large to convert to C long`.
    Overflow,
}

impl std::fmt::Display for IntError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid(text) => {
                let shown: String = repr(text).chars().take(200).collect();
                write!(formatter, "invalid literal for int() with base 10: {shown}")
            }
            Self::Digits(count) => write!(
                formatter,
                "Exceeds the limit ({MAX_STR_DIGITS} digits) for integer string conversion: \
                 value has {count} digits; use sys.set_int_max_str_digits() to increase the limit"
            ),
            Self::Overflow => formatter.write_str("Python int too large to convert to C long"),
        }
    }
}

impl std::error::Error for IntError {}

impl eos_numeric::PyException for IntError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Invalid(_) | Self::Digits(_) => "ValueError",
            Self::Overflow => "OverflowError",
        }
    }
}

/// Returns `int(text)` (base 10) of Python 3.13 for a string, as an int64.
///
/// As CPython's `PyLong_FromUnicodeObject`: Unicode decimal digits become ASCII digits
/// and Unicode white space a space; the first other character from U+007F becomes `?`
/// and ends the text. A NUL ends the text that is read, which is then invalid, after the
/// limit of digits is checked on the text before it. ASCII white space
/// around an optional sign and digits with single underscores between them; at most 4300
/// digits, leading zeros counted.
///
/// # Errors
///
/// [`IntError`]: an invalid literal, too many digits, or a value outside int64.
pub fn int(text: &str) -> Result<i64, IntError> {
    let invalid = || IntError::Invalid(text.to_owned());
    let mut ascii: Vec<u8> = Vec::with_capacity(text.len());
    for character in text.chars() {
        if let Ok(byte) = u8::try_from(character)
            && byte < 0x7f
        {
            ascii.push(byte);
        } else if is_space(character) {
            ascii.push(b' ');
        } else if let Some(digit) = decimal(character) {
            ascii.push(b'0' + digit);
        } else {
            // `_PyUnicode_TransformDecimalAndSpaceToASCII` ends the text with `?` there.
            ascii.push(b'?');
            break;
        }
    }
    let nul = ascii.iter().position(|&byte| byte == 0);
    let read = ascii.get(..nul.unwrap_or(ascii.len())).unwrap_or(&[]);
    let mut position = read
        .iter()
        .take_while(|&&byte| is_ascii_space(byte))
        .count();
    let negative = match read.get(position) {
        Some(b'-') => {
            position += 1;
            true
        }
        Some(b'+') => {
            position += 1;
            false
        }
        _ => false,
    };
    let mut digits: Vec<u8> = Vec::new();
    let mut previous_underscore = true;
    while let Some(&byte) = read.get(position) {
        if byte == b'_' {
            if previous_underscore {
                return Err(invalid());
            }
            previous_underscore = true;
        } else if byte.is_ascii_digit() {
            digits.push(byte - b'0');
            previous_underscore = false;
        } else {
            break;
        }
        position += 1;
    }
    if digits.is_empty() || previous_underscore {
        return Err(invalid());
    }
    position += read
        .get(position..)
        .unwrap_or(&[])
        .iter()
        .take_while(|&&byte| is_ascii_space(byte))
        .count();
    if position != read.len() {
        return Err(invalid());
    }
    if digits.len() > MAX_STR_DIGITS {
        return Err(IntError::Digits(digits.len()));
    }
    if nul.is_some() {
        return Err(invalid());
    }
    let mut magnitude: u64 = 0;
    for &digit in &digits {
        magnitude = magnitude
            .checked_mul(10)
            .and_then(|m| m.checked_add(u64::from(digit)))
            .ok_or(IntError::Overflow)?;
    }
    if negative {
        0_i64
            .checked_sub_unsigned(magnitude)
            .ok_or(IntError::Overflow)
    } else {
        i64::try_from(magnitude).map_err(|_| IntError::Overflow)
    }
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
        return dg_strtod(number, MAX_DIGITS).ok_or_else(invalid);
    }
    match inf_or_nan(number) {
        Some((length, value)) if length == number.len() => Ok(value),
        _ => Err(invalid()),
    }
}

/// Returns `repr(value)` of a Python float, which is also its `str()`.
///
/// The digits are the shortest that read back as the value, of these the ones nearest
/// to it (`float_repr_style` `short`). Rust's shortest digits (`{:e}`) can differ from
/// them where two candidates are equally short: the digits are written again with that
/// precision (`{:.*e}`, correctly rounded) and kept if they read back the same. The
/// number is written without an exponent if its decimal point lies from 4 places before
/// the first digit to 16 after it, else as `d.ddde+XX`.
#[must_use]
pub fn float_repr(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf" } else { "-inf" }.to_owned();
    }
    let shortest = format!("{value:e}");
    let count = shortest.split_once('e').map_or(0, |(mantissa, _)| {
        mantissa.bytes().filter(u8::is_ascii_digit).count()
    });
    let rounded = format!("{:.*e}", count.saturating_sub(1), value);
    let chosen = if rounded.parse::<f64>() == Ok(value) {
        rounded
    } else {
        shortest
    };
    let (mantissa, exponent) = chosen.split_once('e').unwrap_or((&chosen, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let mut digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    while digits.len() > 1 && digits.ends_with('0') {
        digits.pop();
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    if digits == "0" {
        return format!("{sign}0.0");
    }
    // value = 0.digits × 10^point
    let point = exponent + 1;
    let length = i32::try_from(digits.len()).unwrap_or(i32::MAX);
    let zeros = |count: i32| "0".repeat(usize::try_from(count).unwrap_or(0));
    if -4 < point && point <= 16 {
        if point <= 0 {
            format!("{sign}0.{}{digits}", zeros(-point))
        } else if point >= length {
            format!("{sign}{digits}{}.0", zeros(point - length))
        } else {
            let (whole, fraction) = digits.split_at(usize::try_from(point).unwrap_or(0));
            format!("{sign}{whole}.{fraction}")
        }
    } else {
        let (first, rest) = digits.split_at(1);
        let fraction = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        let exponent = point - 1;
        let exponent_sign = if exponent < 0 { '-' } else { '+' };
        format!(
            "{sign}{first}{fraction}e{exponent_sign}{:02}",
            exponent.abs()
        )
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

/// The capital sigma, which `str.lower()` maps by its neighbours.
const CAPITAL_SIGMA: char = '\u{3a3}';

/// Returns whether a code point lies in one of sorted runs `(first, last)`.
fn in_runs(runs: &[(u32, u32)], character: char) -> bool {
    let code = u32::from(character);
    let run = runs.partition_point(|&(_, last)| last < code);
    runs.get(run).is_some_and(|&(first, _)| first <= code)
}

/// Returns the lower case of a character that `str.lower()` maps to one character, or
/// the character itself.
fn lower_one(character: char) -> char {
    let code = u32::from(character);
    let run = tables::LOWER.partition_point(|&(_, last, _, _)| last < code);
    match tables::LOWER.get(run) {
        Some(&(first, _, step, delta)) if first <= code && (code - first) % step == 0 => code
            .checked_add_signed(delta)
            .and_then(char::from_u32)
            .expect("the table maps to characters"),
        _ => character,
    }
}

/// Returns whether the capital sigma at `index` of `characters` becomes the final sigma,
/// `handle_capital_sigma` of CPython: after a cased character and not before one, past
/// case-ignorable characters on both sides.
fn is_final_sigma(characters: &[char], index: usize) -> bool {
    let ignorable = |character: &&char| in_runs(tables::CASE_IGNORABLE, **character);
    let before = characters[..index].iter().rev().find(|c| !ignorable(c));
    let after = characters[index + 1..].iter().find(|c| !ignorable(c));
    before.is_some_and(|&c| in_runs(tables::CASED, c))
        && !after.is_some_and(|&c| in_runs(tables::CASED, c))
}

/// Returns `text.lower()` of Python 3.13: the full lower case mapping of its Unicode
/// database, with the rule of the final sigma. Rust's `to_lowercase` follows a newer
/// Unicode version and differs.
#[must_use]
pub fn lower(text: &str) -> String {
    let characters: Vec<char> = text.chars().collect();
    let mut lowered = String::with_capacity(text.len());
    for (index, &character) in characters.iter().enumerate() {
        if character == CAPITAL_SIGMA {
            lowered.push(if is_final_sigma(&characters, index) {
                '\u{3c2}'
            } else {
                '\u{3c3}'
            });
        } else if let Ok(special) =
            tables::LOWER_SPECIAL.binary_search_by_key(&u32::from(character), |&(code, _)| code)
        {
            lowered.extend(
                tables::LOWER_SPECIAL[special]
                    .1
                    .iter()
                    .map(|&code| char::from_u32(code).expect("the table maps to characters")),
            );
        } else {
            lowered.push(lower_one(character));
        }
    }
    lowered
}

#[cfg(test)]
mod tests {
    use super::{decimal, dg_strtod, float, float_repr, is_printable, is_space, repr};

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

    #[test]
    fn floats_as_python_writes_them() {
        // repr of Python 3.13.
        for (value, text) in [
            (1.5, "1.5"),
            (0.1, "0.1"),
            (-0.0, "-0.0"),
            (0.0, "0.0"),
            (410.0, "410.0"),
            (1e16, "1e+16"),
            (9_999_999_999_999_998.0, "9999999999999998.0"),
            (0.0001, "0.0001"),
            (0.00001, "1e-05"),
            (1.234_567_890_123_456_8e17, "1.2345678901234568e+17"),
            (5e-324, "5e-324"),
            (f64::MAX, "1.7976931348623157e+308"),
            (f64::from_bits(3), "1.5e-323"),
            (f64::NAN, "nan"),
            (f64::NEG_INFINITY, "-inf"),
            (100_000.5, "100000.5"),
            (1e22, "1e+22"),
            (123_456.789, "123456.789"),
        ] {
            assert_eq!(float_repr(value), text, "{value:e}");
        }
    }

    #[test]
    fn refuses_more_digits_than_the_limit() {
        // _Py_dg_strtod counts the mantissa from its first digit that is not zero, and the
        // whole fraction.
        assert_eq!(dg_strtod(b"0001234", 4), Some(1234.0));
        assert_eq!(dg_strtod(b"12345", 4), None);
        assert_eq!(dg_strtod(b"0.0001", 4), Some(0.0001));
        assert_eq!(dg_strtod(b"0.00001", 4), None);
        assert_eq!(dg_strtod(b"12.34", 4), Some(12.34));
        assert_eq!(dg_strtod(b"12.345", 4), None);
        assert_eq!(dg_strtod(b"1e0000000000000000005", 4), Some(1e5));
        assert_eq!(dg_strtod(b"1e1100000001", 4), Some(f64::INFINITY));
        assert_eq!(dg_strtod(b"-1e-1100000001", 4), Some(-0.0));
    }
}
