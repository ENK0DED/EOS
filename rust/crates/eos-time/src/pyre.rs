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
//! - With `ignore_case`, every literal and class becomes the explicit set of characters
//!   `sre` matches (`Lib/re/_compiler.py`, `Modules/_sre/sre.c` of CPython 3.13): a
//!   character `c` matches a literal `L` if `lower(c) == lower(L)` or `lower(c)` is one of
//!   `_EXTRA_CASES[lower(L)]`, and a class if `lower(c)` is in the set of the lowered
//!   members and their extra cases (`lower` is `_sre.unicode_tolower`, tables generated
//!   from the reference). So `i` matches `İ` and `ı`, `[A-Z]` also `ſ` and `K` (Kelvin),
//!   which the `regex` crate's case folding does not. Categories (`\d`, `\s`) are not
//!   affected (no character lowers into or out of them). The patterns are constants of
//!   the port and hold only BMP characters, where `sre` uses this rule; its rule for
//!   non-BMP class members is not ported (`translate` refuses them).
//!
//! Nothing here panics: a pattern that the translation or the `regex` crate refuses (an
//! unclosed class with `ignore_case`, a non-BMP member of such a class, a construct the
//! `regex` crate does not have) is a typed `NotImplementedError` ([`not_ported`]).

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;

use crate::error::{Kind, PyError, PyResult};
use crate::pystr;
use crate::unicode_tables::{DECIMAL_ZEROS, SPACE, SRE_EXTRA, SRE_LOWER};

/// `_sre.unicode_tolower(c)`.
fn sre_lower(c: u32) -> u32 {
    SRE_LOWER
        .binary_search_by_key(&c, |&(k, _)| k)
        .map_or(c, |i| SRE_LOWER[i].1[0])
}

/// The characters whose `sre_lower` is `t`.
fn preimage(t: u32) -> Vec<u32> {
    static REVERSE: LazyLock<HashMap<u32, Vec<u32>>> = LazyLock::new(|| {
        let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
        for &(c, l) in SRE_LOWER {
            map.entry(l[0]).or_default().push(c);
        }
        map
    });
    let mut out = Vec::new();
    if sre_lower(t) == t {
        out.push(t);
    }
    if let Some(cs) = REVERSE.get(&t) {
        out.extend_from_slice(cs);
    }
    out
}

/// `_EXTRA_CASES[lo]`.
fn extra_cases(lo: u32) -> &'static [u32] {
    SRE_EXTRA
        .binary_search_by_key(&lo, |&(k, _)| k)
        .map_or(&[], |i| SRE_EXTRA[i].1)
}

/// The characters `sre` matches for a set of members (already lowered sets are given
/// as members): `c` with `lower(c)` in `{lower(m)} + extra cases`.
fn ignore_case_set(members: &[u32]) -> Vec<u32> {
    let mut targets: Vec<u32> = Vec::new();
    for &m in members {
        let lo = sre_lower(m);
        targets.push(lo);
        targets.extend_from_slice(extra_cases(lo));
    }
    targets.sort_unstable();
    targets.dedup();
    let mut out: Vec<u32> = targets.into_iter().flat_map(preimage).collect();
    out.sort_unstable();
    out.dedup();
    out
}

fn push_set(out: &mut String, set: &[u32]) {
    let mut i = 0;
    while i < set.len() {
        let mut j = i;
        while j + 1 < set.len() && set[j + 1] == set[j] + 1 {
            j += 1;
        }
        push_range(out, set[i], set[j]);
        i = j + 1;
    }
}

/// A class body of a constant pattern: members and categories.
struct Class {
    negate: bool,
    members: Vec<u32>,
    categories: String,
}

fn parse_class(
    chars: &mut std::iter::Peekable<std::str::Chars<'_>>,
    digits: &str,
    spaces: &str,
) -> Result<Class, &'static str> {
    let mut class = Class {
        negate: false,
        members: Vec::new(),
        categories: String::new(),
    };
    if chars.peek() == Some(&'^') {
        class.negate = true;
        chars.next();
    }
    let mut first = true;
    let mut prev: Option<u32> = None;
    let mut range_pending = false;
    loop {
        let c = chars.next().ok_or("an unclosed class")?;
        let item = match c {
            ']' if !first => break,
            '\\' => match chars.next().ok_or("an incomplete escape")? {
                'd' => {
                    class.categories.push_str(digits);
                    None
                }
                's' => {
                    class.categories.push_str(spaces);
                    None
                }
                e => Some(e as u32),
            },
            '-' if prev.is_some() && !range_pending && chars.peek() != Some(&']') => {
                range_pending = true;
                first = false;
                continue;
            }
            c => Some(c as u32),
        };
        first = false;
        match (item, range_pending, prev) {
            (Some(hi), true, Some(lo)) => {
                class.members.extend(lo + 1..=hi);
                range_pending = false;
                prev = None;
            }
            (Some(v), _, _) => {
                class.members.push(v);
                prev = Some(v);
            }
            (None, _, _) => prev = None,
        }
    }
    if class.members.iter().any(|&m| m > 0xFFFF) {
        return Err("a non-BMP member of a case-insensitive class");
    }
    Ok(class)
}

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

/// The typed error of a pattern the port does not run.
pub fn not_ported(pattern: &str, why: &str) -> PyError {
    PyError::new(
        Kind::NotImplementedError,
        format!("re pattern {} is not ported: {why}", pystr::repr(pattern)),
    )
}

/// Translate a Python pattern (see the module documentation).
///
/// # Errors
///
/// [`not_ported`] for a class with `ignore_case` that is not closed or holds a member
/// beyond the BMP.
pub fn translate(pattern: &str, ascii: bool, ignore_case: bool) -> PyResult<String> {
    translate_with(pattern, ascii, ignore_case, "(?:\\n?\\z)")
}

fn translate_with(pattern: &str, ascii: bool, ignore_case: bool, dollar: &str) -> PyResult<String> {
    let digits = digit_ranges(ascii);
    let spaces = space_ranges(ascii);
    let mut out = String::new();
    let mut in_class = false;
    let mut chars = pattern.chars().peekable();
    let literal = |out: &mut String, c: char| {
        let set = ignore_case_set(&[c as u32]);
        if set == [c as u32] {
            out.push(c);
        } else {
            out.push('[');
            push_set(out, &set);
            out.push(']');
        }
    };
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
            '[' if ignore_case && !in_class => {
                let class = parse_class(&mut chars, &digits, &spaces)
                    .map_err(|why| not_ported(pattern, why))?;
                out.push('[');
                if class.negate {
                    out.push('^');
                }
                push_set(&mut out, &ignore_case_set(&class.members));
                out.push_str(&class.categories);
                out.push(']');
            }
            '[' if !in_class => {
                in_class = true;
                out.push('[');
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
                out.push(']');
            }
            '$' if !in_class => out.push_str(dollar),
            c if ignore_case && !in_class && c.is_alphabetic() => literal(&mut out, c),
            _ => out.push(c),
        }
    }
    Ok(out)
}

/// Compile a translated Python pattern (`re.compile(pattern).search`).
///
/// # Errors
///
/// [`not_ported`] when the translation or the `regex` crate refuses the pattern.
pub fn compile(pattern: &str, ascii: bool, ignore_case: bool) -> PyResult<Regex> {
    build(pattern, &translate(pattern, ascii, ignore_case)?)
}

fn build(pattern: &str, translated: &str) -> PyResult<Regex> {
    Regex::new(translated).map_err(|e| not_ported(pattern, &e.to_string()))
}

/// `re.match`: a match anchored at the start.
///
/// # Errors
///
/// As [`compile`].
pub fn match_start(pattern: &str, ascii: bool, ignore_case: bool) -> PyResult<Regex> {
    compile(&format!("\\A(?:{pattern})"), ascii, ignore_case)
}

/// `re.fullmatch`: a match of the whole string.
///
/// # Errors
///
/// As [`compile`].
pub fn full(pattern: &str, ascii: bool, ignore_case: bool) -> PyResult<Regex> {
    let translated = translate_with(&format!("\\A(?:{pattern})\\z"), ascii, ignore_case, "\\z")?;
    build(pattern, &translated)
}

/// The compiled pattern of a constant (a `LazyLock` of [`compile`], [`match_start`] or
/// [`full`]).
///
/// # Errors
///
/// The error the compilation returned.
pub fn constant(compiled: &PyResult<Regex>) -> PyResult<&Regex> {
    compiled.as_ref().map_err(Clone::clone)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full(pattern: &str, ascii: bool, ignore_case: bool) -> Regex {
        super::full(pattern, ascii, ignore_case).unwrap_or_else(|e| panic!("{e}"))
    }

    fn match_start(pattern: &str, ascii: bool, ignore_case: bool) -> Regex {
        super::match_start(pattern, ascii, ignore_case).unwrap_or_else(|e| panic!("{e}"))
    }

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
        // A class range with IGNORECASE: `[a-z]` takes İ, ı, ſ and K like sre.
        for c in ["İ", "ı", "\u{17f}", "\u{212a}"] {
            assert!(full("[a-z]", false, true).is_match(c), "{c}");
        }
        // sre's rules, from CPython 3.13: `i` matches İ and ı; [A-Za-z_] also ſ and K.
        assert!(full("i", false, true).is_match("İ") && full("i", false, true).is_match("ı"));
        assert!(full("[A-Za-z_]", false, true).is_match("\u{17f}"));
        assert!(full("[A-Za-z_]", false, true).is_match("\u{212a}"));
        assert!(!full("[^A-Z]", false, true).is_match("\u{212a}"));
        assert!(
            full("UTC", false, true).is_match("utc")
                && !full("U", false, true).is_match("\u{1d1c}")
        );
        assert!(!full(r"ab$", false, false).is_match("ab\n"));
        assert!(full(r"[A-Za-z0-9-+]+", false, false).is_match("a-+"));
    }

    #[test]
    fn refused_patterns_are_typed_errors() {
        type Compiler = fn(&str, bool, bool) -> PyResult<Regex>;
        let compilers: [(&str, Compiler); 3] = [
            ("compile", super::compile),
            ("match_start", super::match_start),
            ("full", super::full),
        ];
        // A lookbehind the regex crate rejects after the translation, an unclosed class
        // with and without ignore case, a class the regex crate cannot fold, an unclosed
        // group.
        for (name, compiler) in compilers {
            for (pattern, ignore_case) in [
                ("(?<=a)b", false),
                ("(?<=a)b", true),
                ("[a", true),
                ("[a", false),
                ("[\u{1F600}]", true),
                ("(a", false),
            ] {
                let error = compiler(pattern, false, ignore_case).err();
                assert_eq!(
                    error.map(|e| e.kind),
                    Some(Kind::NotImplementedError),
                    "{name} {pattern} {ignore_case}"
                );
            }
        }
        assert!(super::compile("a[", false, false).is_err());
    }
}
