//! The part of `pandas.read_csv` that `pvlib/pvsystem.py:_parse_raw_sam_df` calls:
//! `read_csv(text, index_col=0, skiprows=[1, 2])` with the C parser of pandas 3.1.1
//! (`pandas/_libs/src/parser/tokenizer.cpp`, `pandas/_libs/parsers.pyx`) and the default
//! options: comma, double quote, doubled quotes, blank lines skipped, the default strings
//! for missing values, low memory.
//!
//! The tokenizer is the state machine of `tokenize_bytes` for these options, including
//! its line counting (a quoted line break does not count), its handling of `\r`, and two
//! effects of reading the text in blocks of 256 KiB: a byte order mark is removed at the
//! start of a block while no line has ended, and the blanks of a line of blanks that a
//! block boundary cuts are dropped. The types follow `_convert_tokens`: int64, else
//! (on overflow) uint64 or Python ints, else float64, else bool, else text, for each block
//! of `buffer_lines` rows. The index is then converted a second time, as `_agg_index`
//! does (`index_of`).

use std::mem;

use super::{SamError, Unsupported};
use crate::decimal;

/// Bytes the parser reads from its source at a time (`DEFAULT_CHUNKSIZE`).
const BLOCK: usize = 256 * 1024;

/// `DEFAULT_BUFFER_HEURISTIC`: the rows of a chunk of `low_memory` times the width of the
/// table are about this many.
const BUFFER_HEURISTIC: usize = 1 << 20;

/// UTF-8 of U+FEFF.
const BOM: &[u8] = b"\xef\xbb\xbf";

/// The strings `read_csv` reads as a missing value (`STR_NA_VALUES`).
const NA_VALUES: [&[u8]; 19] = [
    b"",
    b"#N/A",
    b"#N/A N/A",
    b"#NA",
    b"-1.#IND",
    b"-1.#QNAN",
    b"-NaN",
    b"-nan",
    b"1.#IND",
    b"1.#QNAN",
    b"<NA>",
    b"N/A",
    b"NA",
    b"NULL",
    b"NaN",
    b"None",
    b"n/a",
    b"nan",
    b"null",
];

/// The digits CPython converts to an int at most (`sys.int_info.default_max_str_digits`).
const MAX_STR_DIGITS: usize = 4300;

/// The states of the tokenizer that these options reach (`ParserState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    StartRecord,
    StartField,
    InField,
    InQuotedField,
    QuoteInQuotedField,
    EatCrnl,
    EatCrnlNop,
    WhitespaceLine,
    StartFieldInSkipLine,
    InFieldInSkipLine,
    InQuotedFieldInSkipLine,
    QuoteInQuotedFieldInSkipLine,
}

impl State {
    fn in_skip_line(self) -> bool {
        matches!(
            self,
            Self::StartFieldInSkipLine
                | Self::InFieldInSkipLine
                | Self::InQuotedFieldInSkipLine
                | Self::QuoteInQuotedFieldInSkipLine
        )
    }
}

/// The records of a text: the header and the rows, every one padded to the width of the
/// one before it.
struct Tokenizer {
    lines: Vec<Vec<Vec<u8>>>,
    fields: Vec<Vec<u8>>,
    field: Vec<u8>,
    /// `file_lines`: the lines ended so far, skipped and blank ones included.
    file_lines: u64,
    state: State,
}

impl Tokenizer {
    fn end_field(&mut self) {
        self.fields.push(mem::take(&mut self.field));
    }

    /// `end_line`: the header and the first row may have any width; a later row with more
    /// fields than the one before it is an error, one with fewer is padded.
    fn end_line(&mut self) -> Result<(), SamError> {
        if self.state.in_skip_line() {
            self.file_lines += 1;
            self.fields.clear();
            return Ok(());
        }
        if let Some(previous) = self.lines.last() {
            let expected = previous.len();
            let in_header = self.lines.len() <= 1;
            if !in_header && self.fields.len() > expected {
                self.file_lines += 1;
                return Err(SamError::TooManyFields {
                    line: self.file_lines,
                    expected,
                    found: self.fields.len(),
                });
            }
            self.fields
                .resize_with(expected.max(self.fields.len()), Vec::new);
        }
        self.file_lines += 1;
        self.lines.push(mem::take(&mut self.fields));
        Ok(())
    }

    /// `skiprows=[1, 2]`: the units and the names of the SAM variables.
    fn skip_this_line(&self) -> bool {
        self.file_lines == 1 || self.file_lines == 2
    }
}

/// Returns the records of a text as `tokenize_bytes` and `parser_handle_eof` split it.
#[expect(clippy::too_many_lines, reason = "one state machine")]
fn tokenize(bytes: &[u8]) -> Result<Tokenizer, SamError> {
    let mut tokenizer = Tokenizer {
        lines: Vec::new(),
        fields: Vec::new(),
        field: Vec::new(),
        file_lines: 0,
        state: State::StartRecord,
    };
    // The first byte of the current block that a backtrack may return to.
    let mut floor = 0;
    let mut checked_block = None;
    let mut position = 0;
    while position < bytes.len() {
        let block = position / BLOCK;
        if checked_block != Some(block) {
            checked_block = Some(block);
            floor = block * BLOCK;
            // CHECK_FOR_BOM at the start of each block while no line has ended.
            let end = bytes.len().min(floor + BLOCK);
            if tokenizer.file_lines == 0 && bytes[floor..end].starts_with(BOM) {
                floor += BOM.len();
                position = floor;
                continue;
            }
        }
        let character = bytes[position];
        let t = &mut tokenizer;
        match t.state {
            State::StartRecord => {
                if t.skip_this_line() {
                    if character == b'"' {
                        t.state = State::InQuotedFieldInSkipLine;
                    } else {
                        t.state = State::InFieldInSkipLine;
                        if character == b'\n' {
                            t.end_line()?;
                            t.state = State::StartRecord;
                        }
                    }
                } else if character == b'\n' {
                    t.file_lines += 1;
                } else if character == b'\r' {
                    t.file_lines += 1;
                    t.state = State::EatCrnlNop;
                } else if character == b' ' || character == b'\t' {
                    t.state = State::WhitespaceLine;
                } else {
                    t.state = State::StartField;
                    continue;
                }
            }
            State::StartField => match character {
                b'\n' => {
                    t.end_field();
                    t.end_line()?;
                    t.state = State::StartRecord;
                }
                b'\r' => {
                    t.end_field();
                    t.state = State::EatCrnl;
                }
                b'"' => t.state = State::InQuotedField,
                b',' => t.end_field(),
                other => {
                    t.field.push(other);
                    t.state = State::InField;
                }
            },
            State::InField => match character {
                b'\n' => {
                    t.end_field();
                    t.end_line()?;
                    t.state = State::StartRecord;
                }
                b'\r' => {
                    t.end_field();
                    t.state = State::EatCrnl;
                }
                b',' => {
                    t.end_field();
                    t.state = State::StartField;
                }
                other => t.field.push(other),
            },
            State::InQuotedField => {
                if character == b'"' {
                    t.state = State::QuoteInQuotedField;
                } else {
                    t.field.push(character);
                }
            }
            State::QuoteInQuotedField => match character {
                b'"' => {
                    t.field.push(b'"');
                    t.state = State::InQuotedField;
                }
                b',' => {
                    t.end_field();
                    t.state = State::StartField;
                }
                b'\n' => {
                    t.end_field();
                    t.end_line()?;
                    t.state = State::StartRecord;
                }
                b'\r' => {
                    t.end_field();
                    t.state = State::EatCrnl;
                }
                other => {
                    t.field.push(other);
                    t.state = State::InField;
                }
            },
            State::EatCrnl => match character {
                b'\n' => {
                    t.end_line()?;
                    t.state = State::StartRecord;
                }
                b',' => {
                    t.end_line()?;
                    t.end_field();
                    t.state = State::StartField;
                }
                _ => {
                    t.end_line()?;
                    t.state = State::StartRecord;
                    continue;
                }
            },
            State::EatCrnlNop => {
                t.state = State::StartRecord;
                if character != b'\n' && character != b',' {
                    continue;
                }
            }
            State::WhitespaceLine => match character {
                b'\n' => {
                    t.file_lines += 1;
                    t.state = State::StartRecord;
                }
                b'\r' => {
                    t.file_lines += 1;
                    t.state = State::EatCrnlNop;
                }
                b' ' | b'\t' => {}
                _ => {
                    // Back to the byte after the last line end, or to the start of the
                    // block, and read the line again as fields.
                    while position > floor && !matches!(bytes[position - 1], b'\n' | b'\r') {
                        position -= 1;
                    }
                    t.state = State::StartField;
                    continue;
                }
            },
            State::StartFieldInSkipLine => match character {
                b'\n' => {
                    t.end_line()?;
                    t.state = State::StartRecord;
                }
                b'\r' => {
                    t.file_lines += 1;
                    t.state = State::EatCrnlNop;
                }
                b'"' => t.state = State::InQuotedFieldInSkipLine,
                b',' => {}
                _ => t.state = State::InFieldInSkipLine,
            },
            State::InFieldInSkipLine => match character {
                b'\n' => {
                    t.end_line()?;
                    t.state = State::StartRecord;
                }
                b'\r' => {
                    t.file_lines += 1;
                    t.state = State::EatCrnlNop;
                }
                b',' => t.state = State::StartFieldInSkipLine,
                _ => {}
            },
            State::InQuotedFieldInSkipLine => {
                if character == b'"' {
                    t.state = State::QuoteInQuotedFieldInSkipLine;
                }
            }
            State::QuoteInQuotedFieldInSkipLine => match character {
                b'"' => t.state = State::InQuotedFieldInSkipLine,
                b'\n' => {
                    t.end_line()?;
                    t.state = State::StartRecord;
                }
                b'\r' => {
                    t.file_lines += 1;
                    t.state = State::EatCrnlNop;
                }
                b',' => t.state = State::StartFieldInSkipLine,
                _ => t.state = State::InFieldInSkipLine,
            },
        }
        position += 1;
    }
    // parser_handle_eof
    match tokenizer.state {
        State::StartRecord | State::WhitespaceLine | State::EatCrnlNop => {}
        State::InQuotedField => {
            return Err(SamError::EofInString {
                row: tokenizer.file_lines,
            });
        }
        State::InField | State::StartField | State::QuoteInQuotedField => {
            tokenizer.end_field();
            tokenizer.end_line()?;
        }
        State::EatCrnl
        | State::StartFieldInSkipLine
        | State::InFieldInSkipLine
        | State::InQuotedFieldInSkipLine
        | State::QuoteInQuotedFieldInSkipLine => tokenizer.end_line()?,
    }
    Ok(tokenizer)
}

/// `isspace_ascii`: space, tab, line feed, vertical tab, form feed, carriage return.
fn is_space(byte: u8) -> bool {
    byte == b' ' || (b'\t'..=b'\r').contains(&byte)
}

fn is_na(token: &[u8]) -> bool {
    NA_VALUES.contains(&token)
}

/// Returns the bytes after the leading `isspace_ascii`.
fn trim_start(token: &[u8]) -> &[u8] {
    let start = token.iter().position(|&byte| !is_space(byte));
    &token[start.unwrap_or(token.len())..]
}

/// Returns whether only `isspace_ascii` follows.
fn only_space(rest: &[u8]) -> bool {
    rest.iter().all(|&byte| is_space(byte))
}

fn count_digits(bytes: &[u8]) -> usize {
    bytes
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count()
}

/// Why a token is not an integer, as `str_to_int64` and `str_to_uint64` report it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IntError {
    NoDigits,
    Overflow,
    InvalidChars,
}

/// Returns the value of decimal digits, `None` if it does not fit 64 bits.
fn digits_value(digits: &[u8]) -> Option<u64> {
    digits.iter().try_fold(0_u64, |value, &digit| {
        value
            .checked_mul(10)
            .and_then(|value| value.checked_add(u64::from(digit - b'0')))
    })
}

/// `str_to_int64`: blanks around, an optional sign, digits.
fn str_to_int64(token: &[u8]) -> Result<i64, IntError> {
    let rest = trim_start(token);
    let (negative, unsigned) = match rest.first() {
        Some(b'-') => (true, &rest[1..]),
        Some(b'+') => (false, &rest[1..]),
        _ => (false, rest),
    };
    let length = count_digits(unsigned);
    if length == 0 {
        return Err(IntError::NoDigits);
    }
    let magnitude = digits_value(&unsigned[..length]);
    let value = magnitude.and_then(|magnitude| {
        if negative {
            0_i64.checked_sub_unsigned(magnitude)
        } else {
            i64::try_from(magnitude).ok()
        }
    });
    let after = &unsigned[length..];
    match value {
        // fast_float stops after the digits; only a number that ends the token overflows.
        None if after.is_empty() => Err(IntError::Overflow),
        None => Err(IntError::InvalidChars),
        Some(_) if !only_space(after) => Err(IntError::InvalidChars),
        Some(value) => Ok(value),
    }
}

/// What `str_to_uint64` saw of a column (`uint_state`).
#[derive(Debug, Default)]
struct UintState {
    seen_sint: bool,
    seen_uint: bool,
    seen_null: bool,
}

/// `str_to_uint64`: a token that starts with a minus counts as signed and is not read
/// (its value is 0).
fn str_to_uint64(token: &[u8], state: &mut UintState) -> Result<u64, IntError> {
    let rest = trim_start(token);
    let unsigned = match rest.first() {
        Some(b'-') => {
            state.seen_sint = true;
            return Ok(0);
        }
        Some(b'+') => &rest[1..],
        _ => rest,
    };
    let length = count_digits(unsigned);
    if length == 0 {
        return Err(IntError::NoDigits);
    }
    let after = &unsigned[length..];
    match digits_value(&unsigned[..length]) {
        None if after.is_empty() => Err(IntError::Overflow),
        None => Err(IntError::InvalidChars),
        Some(_) if !only_space(after) => Err(IntError::InvalidChars),
        Some(value) => {
            if value > i64::MAX.unsigned_abs() {
                state.seen_uint = true;
            }
            Ok(value)
        }
    }
}

/// Returns whether `PyLong_FromString(token, &end, 10)` reads the whole token: blanks
/// around, an optional sign, digits with single underscores between them, at most
/// `MAX_STR_DIGITS` digits.
fn is_python_int(token: &[u8]) -> bool {
    let rest = trim_start(token);
    let rest = rest
        .strip_prefix(b"-")
        .or_else(|| rest.strip_prefix(b"+"))
        .unwrap_or(rest);
    let mut digits = 0;
    let mut position = 0;
    let mut previous_underscore = true;
    while let Some(&byte) = rest.get(position) {
        if byte.is_ascii_digit() {
            digits += 1;
            previous_underscore = false;
        } else if byte == b'_' && !previous_underscore {
            previous_underscore = true;
        } else {
            break;
        }
        position += 1;
    }
    digits > 0 && !previous_underscore && only_space(&rest[position..]) && digits <= MAX_STR_DIGITS
}

/// Returns the length of the number `fast_float` reads at the start of `bytes` (format
/// `general`): an optional minus (or plus), digits with an optional point, at least one
/// digit, an exponent if it has digits.
fn fast_float_length(bytes: &[u8], leading_plus: bool) -> Option<usize> {
    let mut position =
        usize::from(bytes.first() == Some(&b'-') || (leading_plus && bytes.first() == Some(&b'+')));
    let whole = count_digits(&bytes[position..]);
    position += whole;
    let mut fraction = 0;
    if bytes.get(position) == Some(&b'.') {
        position += 1;
        fraction = count_digits(&bytes[position..]);
        position += fraction;
    }
    if whole + fraction == 0 {
        return None;
    }
    if matches!(bytes.get(position), Some(b'e' | b'E')) {
        let mut exponent = position + 1;
        if matches!(bytes.get(exponent), Some(b'+' | b'-')) {
            exponent += 1;
        }
        let digits = count_digits(&bytes[exponent..]);
        if digits > 0 {
            position = exponent + digits;
        }
    }
    Some(position)
}

/// Returns the value `fast_float` gives a number that `fast_float_length` accepted: the
/// double nearest to it, ties to even, for any number of digits.
///
/// `fast_float` stops counting the exponent once it reaches `0x10000000`
/// (`if (exp_number < 0x10000000) exp_number = 10 * exp_number + digit`): further digits
/// of a longer exponent are read but no longer change it.
fn correctly_rounded(number: &[u8]) -> f64 {
    let negative = number.first() == Some(&b'-');
    let rest = number
        .strip_prefix(b"-")
        .or_else(|| number.strip_prefix(b"+"))
        .unwrap_or(number);
    let integer = &rest[..count_digits(rest)];
    let mut rest = &rest[integer.len()..];
    let mut fraction: &[u8] = &[];
    if let Some(after) = rest.strip_prefix(b".") {
        fraction = &after[..count_digits(after)];
        rest = &after[fraction.len()..];
    }
    let mut exponent: i64 = 0;
    if let Some(after) = rest.strip_prefix(b"e").or_else(|| rest.strip_prefix(b"E")) {
        let exponent_negative = after.first() == Some(&b'-');
        let after = after
            .strip_prefix(b"-")
            .or_else(|| after.strip_prefix(b"+"))
            .unwrap_or(after);
        for &digit in &after[..count_digits(after)] {
            if exponent < 0x1000_0000 {
                exponent = 10 * exponent + i64::from(digit - b'0');
            }
        }
        if exponent_negative {
            exponent = -exponent;
        }
    }
    decimal::correctly_rounded(negative, integer, fraction, exponent)
}

/// `try_parse_plain_double`: the whole token is a number, a leading plus allowed.
fn plain_double(token: &[u8]) -> Option<f64> {
    (fast_float_length(token, true)? == token.len()).then(|| correctly_rounded(token))
}

/// `strtol` of the C library after the exponent letter: blanks, a sign, digits. Returns
/// the value, clamped to 64 bits, and the bytes read, `None` without digits.
fn strtol(bytes: &[u8]) -> Option<(i64, usize)> {
    let start = bytes.iter().position(|&byte| !is_space(byte))?;
    let (negative, digits_start) = match bytes[start] {
        b'-' => (true, start + 1),
        b'+' => (false, start + 1),
        _ => (false, start),
    };
    let length = count_digits(&bytes[digits_start..]);
    if length == 0 {
        return None;
    }
    let digits = &bytes[digits_start..digits_start + length];
    let value = digits_value(digits).and_then(|magnitude| {
        if negative {
            0_i64.checked_sub_unsigned(magnitude)
        } else {
            i64::try_from(magnitude).ok()
        }
    });
    let clamped = value.unwrap_or(if negative { i64::MIN } else { i64::MAX });
    Some((clamped, digits_start + length))
}

/// The fallback of `precise_xstrtod_with_end`, which is not correctly rounded: at most 17
/// digits of mantissa, scaled by a power of ten from a table. Returns the value and the
/// bytes read, `None` without digits.
fn xstrtod_fallback(bytes: &[u8]) -> Option<(f64, usize)> {
    const MAX_DIGITS: i64 = 17;
    let power = |exponent: i64| -> f64 { format!("1e{exponent}").parse().expect("a power of ten") };
    let mut position = bytes
        .iter()
        .position(|&byte| !is_space(byte))
        .unwrap_or(bytes.len());
    let negative = bytes.get(position) == Some(&b'-');
    if matches!(bytes.get(position), Some(b'-' | b'+')) {
        position += 1;
    }
    let mut exponent: i64 = 0;
    let mut num_digits: i64 = 0;
    let mut num_decimals: i64 = 0;
    let mut mantissa: u64 = 0;
    let mut saw_digit = false;
    let digit = |position: usize| bytes.get(position).filter(|byte| byte.is_ascii_digit());
    while bytes.get(position) == Some(&b'0') {
        saw_digit = true;
        position += 1;
    }
    while let Some(&byte) = digit(position) {
        if num_digits < MAX_DIGITS {
            mantissa = mantissa * 10 + u64::from(byte - b'0');
            num_digits += 1;
        } else {
            exponent += 1;
        }
        position += 1;
    }
    if bytes.get(position) == Some(&b'.') {
        position += 1;
        if num_digits == 0 {
            while bytes.get(position) == Some(&b'0') {
                saw_digit = true;
                position += 1;
                num_decimals += 1;
            }
        }
        while num_digits < MAX_DIGITS {
            let Some(&byte) = digit(position) else { break };
            mantissa = mantissa * 10 + u64::from(byte - b'0');
            position += 1;
            num_digits += 1;
            num_decimals += 1;
        }
        if num_digits >= MAX_DIGITS {
            while digit(position).is_some() {
                position += 1;
            }
        }
        exponent -= num_decimals;
    }
    if num_digits == 0 && !saw_digit {
        return None;
    }
    #[expect(
        clippy::cast_precision_loss,
        reason = "(double)mantissa of the reference"
    )]
    let mut number = mantissa as f64;
    if negative {
        number = -number;
    }
    if matches!(bytes.get(position), Some(b'e' | b'E'))
        && let Some((value, length)) = strtol(&bytes[position + 1..])
    {
        exponent = exponent.checked_add(value).unwrap_or(value);
        position += 1 + length;
    }
    if exponent > 308 {
        number = if number == 0.0 {
            0.0
        } else if number < 0.0 {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        };
    } else if exponent > 0 {
        number *= power(exponent);
    } else if exponent < -308 {
        if exponent < -616 {
            number = 0.0;
        } else {
            number /= power(-308 - exponent);
            number /= power(308);
        }
    } else {
        number /= power(-exponent);
    }
    while bytes.get(position).is_some_and(|&byte| is_space(byte)) {
        position += 1;
    }
    Some((number, position))
}

/// `precise_xstrtod_with_end` for a whole token (blanks around allowed).
fn precise_xstrtod(token: &[u8]) -> Option<f64> {
    let rest = trim_start(token);
    let after_sign = usize::from(matches!(rest.first(), Some(b'-' | b'+')));
    let starts_number = rest.get(after_sign).is_some_and(u8::is_ascii_digit)
        || (rest.get(after_sign) == Some(&b'.')
            && rest.get(after_sign + 1).is_some_and(u8::is_ascii_digit));
    if starts_number && rest.first() != Some(&b'+') {
        let length = fast_float_length(rest, false)?;
        return only_space(&rest[length..]).then(|| correctly_rounded(&rest[..length]));
    }
    let (value, length) = xstrtod_fallback(token)?;
    (length == token.len()).then_some(value)
}

/// `parse_special_float`: an infinity, signed, in any case.
fn special_float(token: &[u8]) -> Option<f64> {
    let (sign, rest) = match token.first() {
        Some(b'-') => (-1.0, &token[1..]),
        Some(b'+') => (1.0, &token[1..]),
        _ => (1.0, token),
    };
    (rest.eq_ignore_ascii_case(b"inf") || rest.eq_ignore_ascii_case(b"infinity"))
        .then_some(sign * f64::INFINITY)
}

/// The float of a token as `_try_double_nogil` reads it.
fn to_double(token: &[u8]) -> Option<f64> {
    plain_double(token)
        .or_else(|| precise_xstrtod(token))
        .or_else(|| special_float(token))
}

/// The bool of a token as `_try_bool_flex_nogil` reads it.
fn to_boolean(token: &[u8]) -> Option<bool> {
    if token.eq_ignore_ascii_case(b"true") {
        Some(true)
    } else if token.eq_ignore_ascii_case(b"false") {
        Some(false)
    } else {
        None
    }
}

/// A column as the parser returns it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Column {
    /// int64.
    Int(Vec<i64>),
    /// uint64: ints of which one at least is beyond int64.
    UInt(Vec<u64>),
    /// float64: a column of floats, or of ints with a missing value.
    Float(Vec<f64>),
    /// bool.
    Bool(Vec<bool>),
    /// object: bools with a missing value (NaN).
    BoolOrNan(Vec<Option<bool>>),
    /// Text; a missing value is NaN.
    Str(Vec<Option<String>>),
    /// object: Python ints of which one at least does not fit int64, and missing values
    /// (NaN, `None`). The port keeps only the range of each int.
    PyInts(Vec<Option<IntRange>>),
}

impl Column {
    fn same_kind(&self, other: &Self) -> bool {
        mem::discriminant(self) == mem::discriminant(other)
    }

    /// Returns the column as float64 if it is numeric: `concat_compat` of int64, uint64
    /// and float64 chunks.
    fn into_floats(self) -> Result<Vec<f64>, Self> {
        #[expect(clippy::cast_precision_loss, reason = "astype(float64) of numpy")]
        match self {
            Self::Int(values) => Ok(values.into_iter().map(|value| value as f64).collect()),
            Self::UInt(values) => Ok(values.into_iter().map(|value| value as f64).collect()),
            Self::Float(values) => Ok(values),
            other => Err(other),
        }
    }

    fn extend(&mut self, other: Self) {
        match (self, other) {
            (Self::Int(values), Self::Int(more)) => values.extend(more),
            (Self::UInt(values), Self::UInt(more)) => values.extend(more),
            (Self::Float(values), Self::Float(more)) => values.extend(more),
            (Self::Bool(values), Self::Bool(more)) => values.extend(more),
            (Self::BoolOrNan(values), Self::BoolOrNan(more)) => values.extend(more),
            (Self::Str(values), Self::Str(more)) => values.extend(more),
            (Self::PyInts(values), Self::PyInts(more)) => values.extend(more),
            _ => unreachable!("columns of one kind"),
        }
    }
}

fn text(tokens: &[&[u8]], na_filter: bool) -> Column {
    Column::Str(
        tokens
            .iter()
            .map(|token| {
                (!(na_filter && is_na(token)))
                    .then(|| String::from_utf8(token.to_vec()).expect("UTF-8 between ASCII"))
            })
            .collect(),
    )
}

/// Returns a column with the type `_convert_tokens` infers for it.
fn convert(tokens: &[&[u8]]) -> Column {
    // int64
    let mut ints = Vec::with_capacity(tokens.len());
    let mut missing = false;
    let mut int_error = None;
    for token in tokens {
        if is_na(token) {
            missing = true;
            ints.push(None);
            continue;
        }
        match str_to_int64(token) {
            Ok(value) => ints.push(Some(value)),
            Err(error) => {
                int_error = Some(error);
                break;
            }
        }
    }
    match int_error {
        None if missing => {
            #[expect(clippy::cast_precision_loss, reason = "astype(float) of the reference")]
            let floats = ints
                .into_iter()
                .map(|value| value.map_or(f64::NAN, |value| value as f64))
                .collect();
            return Column::Float(floats);
        }
        None => return Column::Int(ints.into_iter().flatten().collect()),
        Some(IntError::Overflow) => {
            if let Some(converted) = convert_unsigned(tokens) {
                return converted;
            }
        }
        Some(IntError::NoDigits | IntError::InvalidChars) => {}
    }
    // float64
    let floats: Option<Vec<f64>> = tokens
        .iter()
        .map(|token| {
            if is_na(token) {
                Some(f64::NAN)
            } else {
                to_double(token)
            }
        })
        .collect();
    if let Some(floats) = floats {
        return Column::Float(floats);
    }
    // bool
    let bools: Option<Vec<Option<bool>>> = tokens
        .iter()
        .map(|token| {
            if is_na(token) {
                Some(None)
            } else {
                to_boolean(token).map(Some)
            }
        })
        .collect();
    if let Some(bools) = bools {
        return if bools.iter().all(Option::is_some) {
            Column::Bool(bools.into_iter().flatten().collect())
        } else {
            Column::BoolOrNan(bools)
        };
    }
    text(tokens, true)
}

/// The uint64 and Python int steps after an int64 overflow; `None` where the cascade goes
/// on with float64.
fn convert_unsigned(tokens: &[&[u8]]) -> Option<Column> {
    let mut state = UintState::default();
    let mut values = Vec::with_capacity(tokens.len());
    for token in tokens {
        if is_na(token) {
            state.seen_null = true;
            continue;
        }
        match str_to_uint64(token, &mut state) {
            Ok(value) => values.push(value),
            Err(IntError::Overflow) => return Some(python_ints(tokens)),
            Err(IntError::NoDigits | IntError::InvalidChars) => return None,
        }
    }
    if state.seen_uint && (state.seen_sint || state.seen_null) {
        // "Cannot convert to numerical dtype": text, missing values left as they are.
        return Some(text(tokens, false));
    }
    if state.seen_sint {
        return Some(python_ints(tokens));
    }
    Some(Column::UInt(values))
}

/// `_try_pylong`: Python ints, or text if one token is not an int literal.
fn python_ints(tokens: &[&[u8]]) -> Column {
    if tokens
        .iter()
        .any(|token| !is_na(token) && !is_python_int(token))
    {
        return text(tokens, false);
    }
    Column::PyInts(
        tokens
            .iter()
            .map(|token| {
                if is_na(token) {
                    return None;
                }
                let digits: Vec<u8> = token.iter().copied().filter(|&byte| byte != b'_').collect();
                int_range(&digits)
            })
            .collect(),
    )
}

/// The index of a table: the first column.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Index {
    /// Text; a missing value is NaN.
    Names(Vec<Option<String>>),
    /// Values that are not text, of the kind `lib.infer_dtype` gives them: `integer`,
    /// `floating` or `boolean`.
    NotText(&'static str),
    /// Python ints of an index that the header names, one of which `float()` rounds to an
    /// infinity: the second conversion raises `OverflowError`.
    IntTooLargeForFloat,
}

/// A table as `read_csv(..., index_col=0, skiprows=[1, 2])` returns it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Table {
    /// The names of the columns after the index, made unique as `mangle_dupe_names` does.
    pub(crate) columns: Vec<String>,
    /// The index: the first column.
    pub(crate) index: Index,
    /// The other columns; none if the index is not text.
    pub(crate) data: Vec<Column>,
}

/// `mangle_dupe_names`: a repeated name gets `.1`, `.2` and so on, skipping names that
/// exist; empty names (`Unnamed: i`) after the others.
fn mangle_dupe_names(mut names: Vec<String>, unnamed: &[usize]) -> Vec<String> {
    let order: Vec<usize> = (0..names.len())
        .filter(|position| !unnamed.contains(position))
        .chain(unnamed.iter().copied())
        .collect();
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for position in order {
        let old = names[position].clone();
        let mut name = old.clone();
        let mut count = counts.get(&name).copied().unwrap_or(0);
        while count > 0 {
            counts.insert(old.clone(), count + 1);
            name = format!("{old}.{count}");
            if names.contains(&name) {
                count += 1;
            } else {
                count = counts.get(&name).copied().unwrap_or(0);
            }
        }
        names[position] = name.clone();
        counts.insert(name, count + 1);
    }
    names
}

/// Converts each chunk of `low_memory` and joins them: numeric chunks of different types
/// as float64; other chunks of different types are not supported (pandas joins them as
/// object with a `DtypeWarning`).
fn convert_chunks(
    rows: &[Vec<Vec<u8>>],
    column: usize,
    buffer_lines: usize,
) -> Result<Column, SamError> {
    let mut joined: Option<Column> = None;
    for chunk in rows.chunks(buffer_lines) {
        let tokens: Vec<&[u8]> = chunk.iter().map(|row| row[column].as_slice()).collect();
        let converted = convert(&tokens);
        joined = Some(match joined {
            None => converted,
            Some(mut joined) if joined.same_kind(&converted) => {
                joined.extend(converted);
                joined
            }
            Some(joined) => match (joined.into_floats(), converted.into_floats()) {
                (Ok(mut floats), Ok(more)) => {
                    floats.extend(more);
                    Column::Float(floats)
                }
                _ => return Err(SamError::Unsupported(Unsupported::MixedChunks { column })),
            },
        });
    }
    Ok(joined.unwrap_or(Column::Str(Vec::new())))
}

/// Returns `pandas.read_csv(text, index_col=0, skiprows=[1, 2])`.
///
/// The index is converted before the other columns, so that names which are not text are
/// the `AttributeError` pvlib raises, not a column that the port does not support.
pub(crate) fn read_csv(text: &str) -> Result<Table, SamError> {
    if text.contains('\0') {
        return Err(SamError::Unsupported(Unsupported::Nul));
    }
    let tokenizer = tokenize(text.as_bytes())?;
    let mut lines = tokenizer.lines.into_iter();
    let Some(header) = lines.next() else {
        return Err(SamError::Empty);
    };
    let rows: Vec<Vec<Vec<u8>>> = lines.collect();
    // leading_cols of `_get_header`: fields of the first row beyond the header.
    let leading = rows
        .first()
        .map_or(0, |first| first.len().saturating_sub(header.len()));
    if leading > 1 {
        return Err(SamError::IndexColumns { leading });
    }
    let implicit_index = leading == 1;
    let mut unnamed = Vec::new();
    let names: Vec<String> = header
        .iter()
        .enumerate()
        .map(|(position, name)| {
            if name.is_empty() {
                unnamed.push(position);
                format!("Unnamed: {position}")
            } else {
                String::from_utf8(name.clone()).expect("UTF-8 between ASCII")
            }
        })
        .collect();
    let names = mangle_dupe_names(names, &unnamed);
    let columns = if implicit_index {
        names
    } else {
        names[1..].to_vec()
    };
    let width = header.len() + leading;
    let mut buffer_lines = 1;
    while buffer_lines * 2 < BUFFER_HEURISTIC / width {
        buffer_lines *= 2;
    }
    if rows.is_empty() {
        return Ok(Table {
            columns,
            index: Index::Names(Vec::new()),
            data: (1..width).map(|_| Column::Str(Vec::new())).collect(),
        });
    }
    let index = index_of(convert_chunks(&rows, 0, buffer_lines)?, implicit_index);
    // Names that are not text fail in pvlib before the other columns matter.
    let data = if matches!(index, Index::Names(_)) {
        (1..width)
            .map(|column| convert_chunks(&rows, column, buffer_lines))
            .collect::<Result<Vec<Column>, SamError>>()?
    } else {
        Vec::new()
    };
    Ok(Table {
        columns,
        index,
        data,
    })
}

/// Returns the index pandas builds from the first column.
///
/// An index that the header names is converted a second time (`_agg_index` calls
/// `_infer_types`, which tries `lib.maybe_convert_numeric` and `maybe_convert_bool`). That
/// changes columns of Python ints and columns of text that the parser left unconverted
/// after an int overflow ([`text`] without missing values). An implicit index, which
/// the header does not name, is not converted again.
fn index_of(column: Column, implicit_index: bool) -> Index {
    match column {
        Column::Int(_) | Column::UInt(_) => Index::NotText("integer"),
        Column::Bool(_) => Index::NotText("boolean"),
        // `maybe_convert_numeric` makes bools with NaN floats.
        Column::BoolOrNan(_) if implicit_index => Index::NotText("boolean"),
        Column::Float(_) | Column::BoolOrNan(_) => Index::NotText("floating"),
        Column::PyInts(_) if implicit_index => Index::NotText("integer"),
        // `maybe_convert_numeric` stores every int as a float first (`floats[i] = val`),
        // which raises for an int that rounds beyond the largest double, wherever it is.
        Column::PyInts(ints) if ints.contains(&Some(IntRange::TooLargeForFloat)) => {
            Index::IntTooLargeForFloat
        }
        Column::PyInts(ints) => {
            // Python ints and NaN become floats, unless an int in [2**63, 2**64) makes
            // them the uint64 conflict, which keeps the objects: "integer", with the NaN
            // skipped by `infer_dtype`.
            let missing = ints.contains(&None);
            let unsigned = ints.contains(&Some(IntRange::Unsigned));
            Index::NotText(if missing && !unsigned {
                "floating"
            } else {
                "integer"
            })
        }
        Column::Str(names) if implicit_index => Index::Names(names),
        Column::Str(names) => infer_names(names),
    }
}

/// The ints that `Seen.saw_int` of pandas tells apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IntRange {
    /// In `[-2**63, 0)`: `sint_`.
    Negative,
    /// In `[0, 2**63)`.
    Small,
    /// In `[2**63, 2**64)`: `uint_`.
    Unsigned,
    /// Outside of `[-2**63, 2**64)`: `overflow_`.
    Beyond,
    /// Outside of `[-2**63, 2**64)`, and `float()` of it raises `OverflowError`: from
    /// `2**1024 - 2**970` on in magnitude, which rounds (ties to even) to `2**1024`.
    TooLargeForFloat,
}

/// Returns the range of `int(token)` for a token of blanks around, an optional sign and
/// digits. `None` where `int()` raises: more than `MAX_STR_DIGITS` digits.
fn int_range(token: &[u8]) -> Option<IntRange> {
    let rest = trim_start(token);
    let (negative, rest) = match rest.first() {
        Some(b'-') => (true, &rest[1..]),
        Some(b'+') => (false, &rest[1..]),
        _ => (false, rest),
    };
    let digits = &rest[..count_digits(rest)];
    if digits.len() > MAX_STR_DIGITS {
        return None;
    }
    let significant = &digits[digits.iter().take_while(|&&digit| digit == b'0').count()..];
    let magnitude = if significant.len() > 20 {
        None
    } else {
        digits_value(significant)
    };
    let signed_limit = i64::MAX.unsigned_abs() + 1;
    if magnitude.is_none() && decimal::correctly_rounded(false, significant, b"", 0).is_infinite() {
        return Some(IntRange::TooLargeForFloat);
    }
    Some(match (negative, magnitude) {
        (_, Some(0)) => IntRange::Small,
        (true, Some(value)) if value <= signed_limit => IntRange::Negative,
        (true, _) | (false, None) => IntRange::Beyond,
        (false, Some(value)) if value < signed_limit => IntRange::Small,
        (false, Some(_)) => IntRange::Unsigned,
    })
}

/// Returns what `floatify` of pandas reads of a token: `None` if it raises, else whether
/// the number may be an int (`maybe_int`: no point and no exponent).
fn floatify(token: &[u8]) -> Option<bool> {
    if precise_xstrtod(token).is_some() {
        return Some(!token.iter().any(|&byte| matches!(byte, b'.' | b'e' | b'E')));
    }
    special_float(token).map(|_| false)
}

/// The texts `maybe_convert_bool` reads as bools.
const BOOL_TEXTS: [&str; 6] = ["True", "TRUE", "true", "False", "FALSE", "false"];

/// Returns the index `_infer_types` makes of names that the parser read as text: the
/// names, with the missing values that `sanitize_objects` finds, or the kind of the
/// numbers or bools they convert to.
fn infer_names(names: Vec<Option<String>>) -> Index {
    // lib.maybe_convert_numeric(values, na_values, convert_empty=False); `Seen` of it.
    let mut null = false;
    let mut float = false;
    let mut int = false;
    let mut sint = false;
    let mut uint = false;
    let mut numeric = true;
    for name in &names {
        let Some(name) = name else {
            // A NaN of the parser.
            null = true;
            float = true;
            continue;
        };
        let token = name.as_bytes();
        if is_na(token) {
            null = true;
            float = true;
            continue;
        }
        match floatify(token).map(|maybe_int| (maybe_int, int_range(token))) {
            Some((false, _)) => float = true,
            Some((true, Some(range))) => {
                int = true;
                sint |= range == IntRange::Negative;
                uint |= range == IntRange::Unsigned;
                float |= uint && sint;
            }
            // floatify, or int() of more than MAX_STR_DIGITS digits, raises.
            Some((true, None)) | None => {
                numeric = false;
                break;
            }
        }
    }
    if numeric {
        if uint && (null || sint) {
            // check_uint64_conflict: the values as they are.
            return Index::Names(names);
        }
        if float {
            return Index::NotText("floating");
        }
        if int {
            return Index::NotText("integer");
        }
        return Index::Names(names);
    }
    // sanitize_objects, then maybe_convert_bool.
    let names: Vec<Option<String>> = names
        .into_iter()
        .map(|name| name.filter(|name| !is_na(name.as_bytes())))
        .collect();
    let bools = names.iter().all(|name| {
        name.as_deref()
            .is_none_or(|name| BOOL_TEXTS.contains(&name))
    });
    if bools && names.iter().any(Option::is_some) {
        return Index::NotText("boolean");
    }
    Index::Names(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mangles_like_pandas() {
        let names = |list: &[&str]| list.iter().map(|&name| name.to_owned()).collect();
        assert_eq!(
            mangle_dupe_names(names(&["x", "x", "x.1"]), &[]),
            names(&["x", "x.2", "x.1"])
        );
        assert_eq!(
            mangle_dupe_names(names(&["a", "a", "a"]), &[]),
            names(&["a", "a.1", "a.2"])
        );
    }

    #[test]
    fn reads_numbers_like_pandas() {
        assert_eq!(to_double(b"1."), Some(1.0));
        assert_eq!(to_double(b".5"), Some(0.5));
        assert_eq!(to_double(b" +1.5 "), Some(1.5));
        assert_eq!(to_double(b"1e"), None);
        assert_eq!(to_double(b"-Infinity"), Some(f64::NEG_INFINITY));
        assert_eq!(str_to_int64(b" -7 "), Ok(-7));
        assert_eq!(
            str_to_int64(b"9223372036854775808"),
            Err(IntError::Overflow)
        );
        assert_eq!(
            str_to_int64(b"9223372036854775808 "),
            Err(IntError::InvalidChars)
        );
        assert!(is_python_int(b" -1_000 "));
        assert!(!is_python_int(b"1__0"));
    }
}
