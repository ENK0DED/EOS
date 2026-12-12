//! Python `re` patterns on the `regex` crate.
//!
//! The patterns of the reference are Python `re` patterns on `str`. They run on the
//! `regex` crate (same leftmost-first semantics for patterns without look-around and
//! back-references), after these translations:
//!
//! - `\d` is Python's Unicode decimal digit (`str.isdecimal`), `\s` Python's whitespace
//!   (`str.isspace`), both from the tables of CPython 3.13 (`unicode_tables.rs`); with
//!   `ascii` they are `[0-9]` and `[ \t\n\r\x0b\x0c]`.
//! - `$` matches at the end or before a final newline, as in Python (for `re.match`
//!   and searches it takes the newline; under `re.fullmatch` it is the end).
//! - With `ignore_case`, a class holding `A-Z` or `a-z` also holds U+0130 and U+0131,
//!   which Python's case-insensitive matching maps to `i`/`I` (simple case folding, which
//!   `regex` uses, does not).

use regex::Regex;

use crate::unicode_tables::{DECIMAL_ZEROS, SPACE};

fn push_range(out: &mut String, lo: u32, hi: u32) {
    let c = |v: u32| format!("\\x{{{v:X}}}");
    if lo == hi {
        out.push_str(&c(lo));
    } else {
        out.push_str(&c(lo));
        out.push('-');
        out.push_str(&c(hi));
    }
}

fn digit_ranges(ascii: bool) -> String {
    if ascii {
        return "0-9".to_owned();
    }
    let mut out = String::new();
    for &zero in DECIMAL_ZEROS {
        push_range(&mut out, zero, zero + 9);
    }
    out
}

fn space_ranges(ascii: bool) -> String {
    if ascii {
        return " \\t\\n\\r\\x0B\\x0C".to_owned();
    }
    let mut out = String::new();
    for &(lo, hi) in SPACE {
        push_range(&mut out, lo, hi);
    }
    out
}

/// Translate a Python pattern (see the module documentation).
pub fn translate(pattern: &str, ascii: bool, ignore_case: bool) -> String {
    translate_with(pattern, ascii, ignore_case, "(?:\\n?\\z)")
}

fn translate_with(pattern: &str, ascii: bool, ignore_case: bool, dollar: &str) -> String {
    let digits = digit_ranges(ascii);
    let spaces = space_ranges(ascii);
    let mut out = String::new();
    let mut in_class = false;
    let mut class_start = 0;
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' => {
                let Some(n) = chars.next() else {
                    out.push('\\');
                    break;
                };
                match n {
                    'd' if in_class => out.push_str(&digits),
                    'd' => {
                        out.push('[');
                        out.push_str(&digits);
                        out.push(']');
                    }
                    's' if in_class => out.push_str(&spaces),
                    's' => {
                        out.push('[');
                        out.push_str(&spaces);
                        out.push(']');
                    }
                    _ => {
                        out.push('\\');
                        out.push(n);
                    }
                }
            }
            '[' if !in_class => {
                in_class = true;
                out.push('[');
                class_start = out.len();
                if chars.peek() == Some(&'^') {
                    out.push('^');
                    chars.next();
                }
                if chars.peek() == Some(&']') {
                    out.push_str("\\]");
                    chars.next();
                }
            }
            '[' => out.push_str("\\["),
            ']' if in_class => {
                in_class = false;
                if ignore_case {
                    let body = &out[class_start..];
                    if body.contains("A-Z") || body.contains("a-z") {
                        out.push_str("\\x{130}\\x{131}");
                    }
                }
                out.push(']');
            }
            '$' if !in_class => out.push_str(dollar),
            _ => out.push(c),
        }
    }
    let flags = if ignore_case { "(?i)" } else { "" };
    format!("{flags}{out}")
}

/// Compile a translated Python pattern.
///
/// # Panics
///
/// If the pattern does not compile: the patterns are constants of the port.
#[allow(clippy::expect_used)]
pub fn compile(pattern: &str, ascii: bool, ignore_case: bool) -> Regex {
    Regex::new(&translate(pattern, ascii, ignore_case)).expect("pattern of the port compiles")
}

/// `re.match`: a match anchored at the start.
pub fn match_start(pattern: &str, ascii: bool, ignore_case: bool) -> Regex {
    compile(&format!("\\A(?:{pattern})"), ascii, ignore_case)
}

/// `re.fullmatch`: a match of the whole string.
#[allow(clippy::expect_used)]
pub fn full(pattern: &str, ascii: bool, ignore_case: bool) -> Regex {
    let translated = translate_with(&format!("\\A(?:{pattern})\\z"), ascii, ignore_case, "\\z");
    Regex::new(&translated).expect("pattern of the port compiles")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_classes() {
        let digit = full(r"\d+", false, false);
        assert!(digit.is_match("٣٠"));
        assert!(!digit.is_match("²"));
        assert!(full(r"\s", false, false).is_match("\u{1c}"));
        assert!(!full(r"\d", true, false).is_match("٣"));
        let end = match_start(r"ab$", false, false);
        assert!(end.is_match("ab\n"));
        assert!(!end.is_match("ab\n\n"));
        assert!(full("[A-Z]+", false, true).is_match("ı"));
        assert!(!full(r"ab$", false, false).is_match("ab\n"));
        assert!(full(r"[A-Za-z0-9-+]+", false, false).is_match("a-+"));
    }
}
