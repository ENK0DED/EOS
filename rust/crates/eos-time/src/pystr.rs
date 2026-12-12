//! Python's string predicates and number conversions, as CPython 3.13 computes them.
//!
//! The reference tests characters with `str.isdigit`, `str.isspace` and `str.isalpha` and
//! converts with `int(str)` and `float(str)`. These follow Python's Unicode definitions,
//! which differ from Rust's `char` methods: `"\x1c".isspace()` is true, `"²".isdigit()` is
//! true, `int("٢")` is 2, `float("1_0")` is 10.0. The tables come from Python itself
//! (`tools/generate.py`).

use crate::error::{Kind, PyError, PyResult};
use crate::pyint::{BigInt, MAX_STR_DIGITS};
use crate::unicode_tables::{
    ALPHA, CASE_IGNORABLE, CASED, DECIMAL_ZEROS, DIGIT, LOWER, PRINTABLE, SPACE, UPPER,
};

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

/// The entry of a generated case mapping, `None` where the character maps to itself.
pub(crate) fn mapped(table: &[(u32, [u32; 3])], c: char) -> Option<[u32; 3]> {
    let code = u32::from(c);
    table
        .binary_search_by_key(&code, |&(k, _)| k)
        .ok()
        .map(|i| table[i].1)
}

fn push_mapped(out: &mut String, points: [u32; 3]) {
    for p in points.into_iter().take_while(|&p| p != 0) {
        if let Some(ch) = char::from_u32(p) {
            out.push(ch);
        }
    }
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

/// `c.isprintable()`.
pub fn is_printable(c: char) -> bool {
    in_table(PRINTABLE, c)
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

/// `s.upper()`: the full mappings of Python 3.13 (Unicode 15.1), `"ß".upper()` is `"SS"`.
pub fn upper(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match mapped(UPPER, c) {
            Some(points) => push_mapped(&mut out, points),
            None => out.push(c),
        }
    }
    out
}

/// `s.lower()`: the full mappings of Python 3.13 and the final-sigma rule of
/// `Objects/unicodeobject.c:handle_capital_sigma`.
pub fn lower(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        if c == '\u{3a3}' {
            out.push(final_sigma(&chars, i));
            continue;
        }
        match mapped(LOWER, c) {
            Some(points) => push_mapped(&mut out, points),
            None => out.push(c),
        }
    }
    out
}

fn final_sigma(chars: &[char], i: usize) -> char {
    let ignorable = |c: char| in_table(CASE_IGNORABLE, c);
    let cased = |c: char| in_table(CASED, c);
    let before = chars[..i].iter().rev().find(|&&c| !ignorable(c));
    let mut is_final = before.is_some_and(|&c| cased(c));
    if is_final && i + 1 < chars.len() {
        is_final = chars[i + 1..]
            .iter()
            .find(|&&c| !ignorable(c))
            .is_none_or(|&c| !cased(c));
    }
    if is_final { '\u{3c2}' } else { '\u{3c3}' }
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

/// `_PyUnicode_TransformDecimalAndSpaceToASCII`: characters below U+007F stay, Unicode
/// white space becomes `' '`, decimal digits their ASCII digit; the first other
/// character becomes `'?'` and ends the text.
fn to_ascii_number(s: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(s.len());
    for c in s.chars() {
        let code = u32::from(c);
        if code < 127 {
            out.push(code as u8);
        } else if is_space(c) {
            out.push(b' ');
        } else if let Some(d) = decimal_value(c) {
            out.push(b'0' + d as u8);
        } else {
            out.push(b'?');
            break;
        }
    }
    out
}

/// `Py_ISSPACE`: the white space of the C locale.
fn c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// `%.200R`: the `repr` cut after 200 characters.
fn repr_200(s: &str) -> String {
    repr(s).chars().take(200).collect()
}

/// `int(s)` (base 10), as `PyLong_FromUnicodeObject` computes it: Unicode digits and
/// white space as `to_ascii_number`, then C-locale white space around a sign and digits
/// with single underscores between them, at most 4300 digits.
///
/// # Errors
///
/// `ValueError: invalid literal for int() with base 10: '...'` (the `repr` cut after 200
/// characters) and the `ValueError` of Python's limit of digits.
pub fn int(s: &str) -> PyResult<BigInt> {
    let error = || {
        PyError::value(format!(
            "invalid literal for int() with base 10: {}",
            repr_200(s)
        ))
    };
    let ascii = to_ascii_number(s);
    // PyLong_FromString reads a C string: a NUL ends it. It checks that string for junk,
    // then the number of digits; a NUL that ended it leaves the rest unread, an invalid
    // literal after all.
    let nul = ascii.iter().position(|&b| b == 0);
    let text = &ascii[..nul.unwrap_or(ascii.len())];
    let mut i = 0;
    while i < text.len() && c_space(text[i]) {
        i += 1;
    }
    let negative = match text.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let mut digits = Vec::new();
    let mut previous_underscore = true; // no underscore first
    while i < text.len() {
        let b = text[i];
        if b == b'_' {
            if previous_underscore {
                return Err(error());
            }
            previous_underscore = true;
        } else if b.is_ascii_digit() {
            digits.push(b);
            previous_underscore = false;
        } else {
            break;
        }
        i += 1;
    }
    if digits.is_empty() || previous_underscore {
        return Err(error());
    }
    while i < text.len() && c_space(text[i]) {
        i += 1;
    }
    if i != text.len() {
        return Err(error());
    }
    if digits.len() > MAX_STR_DIGITS {
        return Err(PyError::value(format!(
            "Exceeds the limit ({MAX_STR_DIGITS} digits) for integer string conversion: \
             value has {} digits; use sys.set_int_max_str_digits() to increase the limit",
            digits.len()
        )));
    }
    if nul.is_some() {
        return Err(error());
    }
    Ok(BigInt::from_ascii_digits(&digits, negative))
}

/// `float(s)` of a string (`PyFloat_FromString`): the text of `to_ascii_number`, C-locale
/// white space around it, single underscores between digits, then the number correctly
/// rounded (as Rust parses it).
///
/// # Errors
///
/// `ValueError: could not convert string to float: '...'`.
pub fn float(s: &str) -> PyResult<f64> {
    let error = || PyError::value(format!("could not convert string to float: {}", repr(s)));
    let ascii = to_ascii_number(s);
    if ascii.contains(&0) {
        return Err(error());
    }
    let mut start = 0;
    let mut end = ascii.len();
    while start < end && c_space(ascii[start]) {
        start += 1;
    }
    while end > start && c_space(ascii[end - 1]) {
        end -= 1;
    }
    let bytes = &ascii[start..end];
    // Underscores are allowed only between digits.
    let mut cleaned = String::with_capacity(bytes.len());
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
    if cleaned.is_empty() {
        return Err(error());
    }
    let lowered = cleaned.to_ascii_lowercase();
    let unsigned = lowered.strip_prefix(['+', '-']).unwrap_or(&lowered);
    match unsigned {
        "inf" | "infinity" | "nan" => {}
        _ => {
            // `_Py_dg_strtod`: digits with an optional point, then an optional exponent.
            let b = unsigned.as_bytes();
            let mut j = 0;
            let mut mantissa_digits = 0;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
                mantissa_digits += 1;
            }
            if j < b.len() && b[j] == b'.' {
                j += 1;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                    mantissa_digits += 1;
                }
            }
            if mantissa_digits == 0 {
                return Err(error());
            }
            if j < b.len() && b[j] == b'e' {
                j += 1;
                if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
                    j += 1;
                }
                let exponent_start = j;
                while j < b.len() && b[j].is_ascii_digit() {
                    j += 1;
                }
                if j == exponent_start {
                    return Err(error());
                }
            }
            if j != b.len() {
                return Err(error());
            }
        }
    }
    lowered.parse::<f64>().map_err(|_| error())
}

/// The shortest scientific digits of `x` that read back as `x`, as `repr(float)` picks them.
///
/// Rust's `{:e}` has the same length as Python's shortest digits, but where two strings of that
/// length lie equally near the value it takes the larger, and Python (`dtoa` mode 0) the one
/// with the even last digit. Formatting again with the same number of digits rounds the exact
/// value half to even, which is Python's choice; that string is kept when it reads back as `x`.
fn shortest_scientific(x: f64) -> String {
    let sci = format!("{x:e}");
    let mantissa = sci.split_once('e').map_or(sci.as_str(), |(m, _)| m);
    let decimals = mantissa.split_once('.').map_or(0, |(_, frac)| frac.len());
    let even = format!("{x:.decimals$e}");
    if even
        .parse::<f64>()
        .is_ok_and(|y| y.to_bits() == x.to_bits())
    {
        even
    } else {
        sci
    }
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
    let sci = shortest_scientific(x);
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

/// `repr(s)` of a string (`unicode_repr`): quotes chosen as Python chooses them,
/// backslash escapes for `\\`, the quote, tab, newline and carriage return, `\xhh` for
/// the other ASCII control characters, and `\xhh`, `\uhhhh` or `\Uhhhhhhhh` for every
/// character Python does not print (`str.isprintable`: NBSP, U+200B, U+2028, U+FEFF, ...).
pub fn repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(s.len() + 2);
    out.push(quote);
    for c in s.chars() {
        let code = u32::from(c);
        match c {
            '\\' => out.push_str("\\\\"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            _ if code < 0x20 || code == 0x7f => out.push_str(&format!("\\x{code:02x}")),
            _ if code < 0x7f => out.push(c),
            _ if is_printable(c) => out.push(c),
            _ if code <= 0xff => out.push_str(&format!("\\x{code:02x}")),
            _ if code <= 0xffff => out.push_str(&format!("\\u{code:04x}")),
            _ => out.push_str(&format!("\\U{code:08x}")),
        }
    }
    out.push(quote);
    out
}

/// `str.splitlines()`.
pub fn splitlines(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push(std::mem::take(&mut cur));
            }
            '\n' | '\u{0b}' | '\u{0c}' | '\u{1c}' | '\u{1d}' | '\u{1e}' | '\u{85}' | '\u{2028}'
            | '\u{2029}' => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// `bytes.decode("utf-8")` (strict), with the `UnicodeDecodeError` text of CPython.
///
/// # Errors
///
/// `UnicodeDecodeError` at the first invalid sequence.
pub fn decode_utf8(b: &[u8]) -> PyResult<String> {
    match std::str::from_utf8(b) {
        Ok(s) => Ok(s.to_owned()),
        Err(e) => {
            let start = e.valid_up_to();
            let (end, reason) = match e.error_len() {
                None => (b.len(), "unexpected end of data"),
                Some(n) => {
                    let lead = b[start];
                    let reason = if (0x80..=0xc1).contains(&lead) || lead >= 0xf5 {
                        "invalid start byte"
                    } else {
                        "invalid continuation byte"
                    };
                    (start + n, reason)
                }
            };
            let message = if end - start == 1 {
                format!(
                    "'utf-8' codec can't decode byte 0x{:02x} in position {start}: {reason}",
                    b[start]
                )
            } else {
                format!(
                    "'utf-8' codec can't decode bytes in position {start}-{}: {reason}",
                    end - 1
                )
            };
            Err(PyError::new(Kind::UnicodeDecodeError, message))
        }
    }
}

/// The `OSError` subclass and text Python raises for a failed file operation on `path`:
/// `OSError(errno, os.strerror(errno), path)`.
///
/// The class follows CPython's table of errnos (`Objects/exceptions.c`), with the errno
/// numbers of Linux. The text is glibc's `strerror`, which `std::io::Error` also shows.
pub fn os_error(e: &std::io::Error, path: &str) -> PyError {
    let Some(errno) = e.raw_os_error() else {
        return PyError::new(
            Kind::NotImplementedError,
            format!("I/O error on {}", repr(path)),
        );
    };
    let kind = match errno {
        1 | 13 => Kind::PermissionError,
        2 => Kind::FileNotFoundError,
        3 => Kind::ProcessLookupError,
        4 => Kind::InterruptedError,
        10 => Kind::ChildProcessError,
        11 | 114 | 115 => Kind::BlockingIOError,
        17 => Kind::FileExistsError,
        20 => Kind::NotADirectoryError,
        21 => Kind::IsADirectoryError,
        32 | 108 => Kind::BrokenPipeError,
        103 => Kind::ConnectionAbortedError,
        104 => Kind::ConnectionResetError,
        110 => Kind::TimeoutError,
        111 => Kind::ConnectionRefusedError,
        _ => Kind::OsError,
    };
    let shown = std::io::Error::from_raw_os_error(errno).to_string();
    let suffix = format!(" (os error {errno})");
    let text = shown.strip_suffix(&suffix).unwrap_or(&shown);
    PyError::new(kind, format!("[Errno {errno}] {text}: {}", repr(path)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_errors_like_python() {
        // type(e).__name__ and str(e) of OSError(errno, os.strerror(errno), "a/b"), CPython
        // 3.13 on glibc 2.43.
        let cases = [
            (
                1,
                "PermissionError",
                "[Errno 1] Operation not permitted: 'a/b'",
            ),
            (
                2,
                "FileNotFoundError",
                "[Errno 2] No such file or directory: 'a/b'",
            ),
            (3, "ProcessLookupError", "[Errno 3] No such process: 'a/b'"),
            (
                4,
                "InterruptedError",
                "[Errno 4] Interrupted system call: 'a/b'",
            ),
            (5, "OSError", "[Errno 5] Input/output error: 'a/b'"),
            (
                10,
                "ChildProcessError",
                "[Errno 10] No child processes: 'a/b'",
            ),
            (
                11,
                "BlockingIOError",
                "[Errno 11] Resource temporarily unavailable: 'a/b'",
            ),
            (12, "OSError", "[Errno 12] Cannot allocate memory: 'a/b'"),
            (13, "PermissionError", "[Errno 13] Permission denied: 'a/b'"),
            (17, "FileExistsError", "[Errno 17] File exists: 'a/b'"),
            (
                20,
                "NotADirectoryError",
                "[Errno 20] Not a directory: 'a/b'",
            ),
            (21, "IsADirectoryError", "[Errno 21] Is a directory: 'a/b'"),
            (24, "OSError", "[Errno 24] Too many open files: 'a/b'"),
            (32, "BrokenPipeError", "[Errno 32] Broken pipe: 'a/b'"),
            (36, "OSError", "[Errno 36] File name too long: 'a/b'"),
            (
                40,
                "OSError",
                "[Errno 40] Too many levels of symbolic links: 'a/b'",
            ),
            (
                103,
                "ConnectionAbortedError",
                "[Errno 103] Software caused connection abort: 'a/b'",
            ),
            (
                104,
                "ConnectionResetError",
                "[Errno 104] Connection reset by peer: 'a/b'",
            ),
            (
                108,
                "BrokenPipeError",
                "[Errno 108] Cannot send after transport endpoint shutdown: 'a/b'",
            ),
            (
                110,
                "TimeoutError",
                "[Errno 110] Connection timed out: 'a/b'",
            ),
            (
                111,
                "ConnectionRefusedError",
                "[Errno 111] Connection refused: 'a/b'",
            ),
            (
                114,
                "BlockingIOError",
                "[Errno 114] Operation already in progress: 'a/b'",
            ),
            (
                115,
                "BlockingIOError",
                "[Errno 115] Operation now in progress: 'a/b'",
            ),
            (122, "OSError", "[Errno 122] Disk quota exceeded: 'a/b'"),
            (
                133,
                "OSError",
                "[Errno 133] Memory page has hardware error: 'a/b'",
            ),
            (134, "OSError", "[Errno 134] Unknown error 134: 'a/b'"),
            (9999, "OSError", "[Errno 9999] Unknown error 9999: 'a/b'"),
        ];
        for (errno, class, text) in cases {
            let e = os_error(&std::io::Error::from_raw_os_error(errno), "a/b");
            assert_eq!(
                (e.kind.name(), e.message.as_str()),
                (class, text),
                "errno {errno}"
            );
        }
    }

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
            // Two shortest strings equally near: Python keeps the even last digit.
            // 1000000000000000.25 and its negative, written as bits.
            (f64::from_bits(4831355200913801218), "1000000000000000.2"),
            (f64::from_bits(14054727237768577026), "-1000000000000000.2"),
            (f64::from_bits(4830967393216797370), "951524037874519.2"),
            (f64::from_bits(14018523647866130752), "-3820901912362.1562"),
        ];
        for (x, text) in cases {
            assert_eq!(float_repr(x), text);
        }
    }

    #[test]
    fn numbers_like_python() {
        assert_eq!(int(" 1_0 "), Ok(BigInt::from(10)));
        assert_eq!(int("\u{0662}"), Ok(BigInt::from(2)));
        assert!(int("\u{1c}1").is_err());
        assert!(float("1\u{1f}").is_err());
        assert_eq!(int("\u{3000}-1\u{85}"), Ok(BigInt::from(-1)));
        assert_eq!(
            int(&"1".repeat(4301)).map_err(|e| e.message),
            Err(
                "Exceeds the limit (4300 digits) for integer string conversion: value has \
                 4301 digits; use sys.set_int_max_str_digits() to increase the limit"
                    .to_owned()
            )
        );
        assert_eq!(
            int(&"a".repeat(300)).map_err(|e| e.message.chars().count()),
            Err(240)
        );
        assert_eq!(
            repr("\u{200b}\u{a0}\u{1fae9}é'"),
            "\"\\u200b\\xa0\\U0001fae9é'\""
        );
        assert_eq!(upper("ßǛ\u{19b}"), "SSǛ\u{19b}");
        assert_eq!(lower("ΟΣ ΟΣΑ Σ"), "ος οσα σ");
        assert_eq!(lower("İ"), "i\u{307}");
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
