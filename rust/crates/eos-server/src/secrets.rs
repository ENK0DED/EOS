//! `server/rest/secrets.py`: keeps the secrets of the configuration out of REST responses.
//!
//! The configuration holds credentials (access tokens, API keys, a Home Assistant token).
//! The REST API has no authentication, so every configuration response is redacted, and a
//! masked value that comes back (an export imported again, a client that writes back what
//! it read) leaves the stored secret unchanged.
//!
//! The values are [`Value`] trees (`jsonable_encoder` output, request bodies, model dumps).
//! [`redact`] and [`strip_masked`] return new trees and never change their input. They
//! recurse once per nested dict or list, as the reference does; where the reference runs
//! out of Python frames (about 1000) this port stops at [`MAX_NESTING`] containers with
//! Python's `RecursionError`, so that no input can exhaust the stack.
//!
//! The three DSN patterns of the reference use look-around, which the `regex` crate (and
//! so `eos_time::pyre`) cannot express. They are written out here as matchers with the
//! semantics of Python's `re` (`sre` of CPython 3.13, backtracking included, see each
//! matcher); `rust/PORTING.md` lists the cases that prove them.

use eos_pydantic::value::{Dict, EnumKind, Value, py_eq};

use crate::error::{Error, Result};

/// `MASK`.
pub const MASK: &str = "***";

/// The nesting of dicts and lists beyond which [`redact`] and [`strip_masked`] raise
/// `RecursionError`.
///
/// Python raises it when its 1000 frames run out: about 990 levels below a script, fewer
/// below a server request. This bound is lower than both, so every result this port
/// returns is the reference's; between this bound and Python's the reference still
/// returns where this port raises.
pub const MAX_NESTING: usize = 900;

/// `_SECRET_NAMES`.
const SECRET_NAMES: [&str; 10] = [
    "token",
    "access_token",
    "api_key",
    "apikey",
    "password",
    "passwd",
    "secret",
    "dsn",
    "sesskey",
    "eosdash_sesskey",
];

/// `_SECRET_SUFFIXES`.
const SECRET_SUFFIXES: [&str; 6] = [
    "_token",
    "_password",
    "_secret",
    "_api_key",
    "_apikey",
    "_sesskey",
];

// ------------------------------------------------------------------ keys

/// `str.lower()`.
///
/// Rust's `to_lowercase` applies the full Unicode mappings and the final sigma as
/// Python's does; the Unicode versions of the two can differ for characters added after
/// the older one.
fn lower(text: &str) -> String {
    text.to_lowercase()
}

/// `is_secret_key(name)` of a name in lower case.
fn is_secret_lowered(lowered: &str) -> bool {
    SECRET_NAMES.contains(&lowered) || SECRET_SUFFIXES.iter().any(|s| lowered.ends_with(s))
}

/// `is_secret_key(name)`: whether a configuration key names a secret.
#[must_use]
pub fn is_secret_key(name: &str) -> bool {
    is_secret_lowered(&lower(name))
}

/// `str(key)` of a dict key.
///
/// A `str` and a `StrEnum` member are their text, an `IntEnum` member its int, another
/// enum member `Class.NAME`; other values are their `repr`, which is their `str` for the
/// numbers, `None` and tuples. The `str` of a date-time or a model differs from its `repr`,
/// but neither can end in a secret suffix or be a secret name.
fn key_str(key: &Value) -> String {
    match key {
        Value::Str(text) => text.clone(),
        Value::Enum(member) => match member.class.kind {
            EnumKind::StrEnum => member.value().as_str_like().unwrap_or("").to_owned(),
            EnumKind::IntMixin => member.value().repr(),
            EnumKind::Plain | EnumKind::StrMixin => {
                format!("{}.{}", member.class.name, member.name())
            }
        },
        other => other.repr(),
    }
}

/// `is_secret_key(key)` of a dict key.
fn is_secret_dict_key(key: &Value) -> bool {
    is_secret_lowered(&lower(&key_str(key)))
}

/// `key.lower()` of a dict key: only a `str` (also a str enum member) has it.
fn key_lower(key: &Value) -> Result<String> {
    key.as_str_like().map(lower).ok_or_else(|| {
        Error::attribute(format!(
            "'{}' object has no attribute 'lower'",
            key.type_name()
        ))
    })
}

// ------------------------------------------------------------------ the DSN patterns

/// A match: the end of group 1 (the start of group 2) and its end. Group 1 starts the
/// match, so the text before a match and group 1 are kept alike.
#[derive(Clone, Copy)]
struct Hit {
    group1_end: usize,
    end: usize,
}

/// `\s` of a `str` pattern: `str.isspace` (checked against every code point of the
/// reference, golden case `server/secrets/mask_value`).
fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n'
            | '\u{0b}'
            | '\u{0c}'
            | '\r'
            | '\u{1c}'..='\u{1f}'
            | ' '
            | '\u{85}'
            | '\u{a0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200a}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202f}'
            | '\u{205f}'
            | '\u{3000}'
    )
}

/// A lower-case ASCII letter of a pattern under `re.IGNORECASE`: the letter, its upper
/// case and, for `s`, `ſ` (U+017F, an extra case of `sre`). No other character matches the
/// letters of `password` and `pwd` (checked against every code point).
fn letter_matches(c: char, letter: char) -> bool {
    c == letter || c == letter.to_ascii_uppercase() || (letter == 's' && c == '\u{17f}')
}

/// The end of `word` (lower-case ASCII) matched case-insensitively at `at`.
fn word_at(s: &[char], at: usize, word: &str) -> Option<usize> {
    let mut i = at;
    for letter in word.chars() {
        if !s.get(i).is_some_and(|&c| letter_matches(c, letter)) {
            return None;
        }
        i += 1;
    }
    Some(i)
}

/// `^([a-zA-Z][a-zA-Z0-9+.-]*://[^:/@]*:)([^@]*)(?=@)`: the password of a URL.
///
/// `^` matches at the start only (no `MULTILINE`). No quantifier can give back a
/// character to what follows it (the class after each one excludes the next literal), so
/// the greedy runs are the match: group 2 runs to the first `@` after the colon, and there
/// must be one.
fn url_password(s: &[char], at: usize) -> Option<Hit> {
    if at != 0 || !s.first().is_some_and(char::is_ascii_alphabetic) {
        return None;
    }
    let mut i = 1;
    while s
        .get(i)
        .is_some_and(|&c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    {
        i += 1;
    }
    if s.get(i..i + 3) != Some(&[':', '/', '/']) {
        return None;
    }
    i += 3;
    while s.get(i).is_some_and(|&c| !matches!(c, ':' | '/' | '@')) {
        i += 1;
    }
    if s.get(i) != Some(&':') {
        return None;
    }
    let group1_end = i + 1;
    let mut end = group1_end;
    while s.get(end).is_some_and(|&c| c != '@') {
        end += 1;
    }
    (end < s.len()).then_some(Hit { group1_end, end })
}

/// `([?&](?:password|pwd)=)([^&#]*)` with `re.IGNORECASE`: a password parameter of a
/// query. Group 2 runs to the next `&` or `#`, or to the end.
fn query_password(s: &[char], at: usize) -> Option<Hit> {
    if !s.get(at).is_some_and(|&c| matches!(c, '?' | '&')) {
        return None;
    }
    let name_end = ["password", "pwd"]
        .iter()
        .find_map(|word| word_at(s, at + 1, word).filter(|&e| s.get(e) == Some(&'=')))?;
    let group1_end = name_end + 1;
    let mut end = group1_end;
    while s.get(end).is_some_and(|&c| !matches!(c, '&' | '#')) {
        end += 1;
    }
    Some(Hit { group1_end, end })
}

/// `(?<!\S)((?:password|pwd)\s*=\s*)('(?:\\.|[^'\\])*'|\S+)` with `re.IGNORECASE`: a
/// `password=` keyword of a connection string.
///
/// The keyword starts the text or follows whitespace. Backtracking cannot change the
/// match: each `\s*` stops before a character that is no whitespace, which the next item
/// needs. The quoted form is tried first: its items are a backslash with any character
/// but a newline, or a character that is neither a quote nor a backslash, so they end at
/// the first unescaped quote, a backslash before a newline or the end; no shorter
/// repetition is followed by a quote. Without a closing quote the value is the run of
/// non-whitespace from the quote on.
fn keyword_password(s: &[char], at: usize) -> Option<Hit> {
    if at > 0 && !is_space(s[at - 1]) {
        return None;
    }
    let name_end = ["password", "pwd"]
        .iter()
        .find_map(|word| word_at(s, at, word))?;
    let mut i = name_end;
    while s.get(i).copied().is_some_and(is_space) {
        i += 1;
    }
    if s.get(i) != Some(&'=') {
        return None;
    }
    i += 1;
    while s.get(i).copied().is_some_and(is_space) {
        i += 1;
    }
    let group1_end = i;
    if s.get(i) == Some(&'\'') {
        let mut k = i + 1;
        while let Some(&c) = s.get(k) {
            match c {
                '\\' if s.get(k + 1).is_some_and(|&next| next != '\n') => k += 2,
                '\\' | '\'' => break,
                _ => k += 1,
            }
        }
        if s.get(k) == Some(&'\'') {
            return Some(Hit {
                group1_end,
                end: k + 1,
            });
        }
    }
    let mut end = group1_end;
    while s.get(end).is_some_and(|&c| !is_space(c)) {
        end += 1;
    }
    (end > group1_end).then_some(Hit { group1_end, end })
}

/// `_DSN_PASSWORDS`, in their order.
/// A matcher: the match of a pattern at a position.
type Matcher = fn(&[char], usize) -> Option<Hit>;

const DSN_PASSWORDS: [Matcher; 3] = [url_password, query_password, keyword_password];

/// `pattern.finditer(text)`: the matches left to right, each search after the last match
/// (no pattern matches the empty string).
fn find_all(s: &[char], pattern: Matcher) -> Vec<Hit> {
    let mut hits = Vec::new();
    let mut at = 0;
    while at <= s.len() {
        match pattern(s, at) {
            Some(hit) => {
                hits.push(hit);
                at = hit.end;
            }
            None => at += 1,
        }
    }
    hits
}

/// The passwords of a DSN masked: `pattern.sub(lambda m: m.group(1) + MASK, value)` for
/// each pattern in turn, each on the result of the one before.
fn mask_dsn(text: &str) -> String {
    let mut s: Vec<char> = text.chars().collect();
    for pattern in DSN_PASSWORDS {
        let hits = find_all(&s, pattern);
        if hits.is_empty() {
            continue;
        }
        let mut out = Vec::with_capacity(s.len());
        let mut last = 0;
        for hit in hits {
            out.extend_from_slice(&s[last..hit.group1_end]);
            out.extend(MASK.chars());
            last = hit.end;
        }
        out.extend_from_slice(&s[last..]);
        s = out;
    }
    s.into_iter().collect()
}

/// Whether a password of a DSN is the mask, by any of the patterns.
fn dsn_is_masked(text: &str) -> bool {
    let s: Vec<char> = text.chars().collect();
    let mask: Vec<char> = MASK.chars().collect();
    DSN_PASSWORDS.iter().any(|&pattern| {
        find_all(&s, pattern)
            .iter()
            .any(|hit| s[hit.group1_end..hit.end] == mask[..])
    })
}

// ------------------------------------------------------------------ values

/// `mask_value(key, value)` with `key.lower()` given lazily.
fn mask_with(key_lower: impl FnOnce() -> Result<String>, value: &Value) -> Result<Value> {
    if matches!(value, Value::None) || py_eq(value, &Value::from("")) {
        return Ok(value.clone());
    }
    if key_lower()? == "dsn"
        && let Some(text) = value.as_str_like()
    {
        return Ok(Value::Str(mask_dsn(text)));
    }
    Ok(Value::from(MASK))
}

/// `mask_value(key, value)`: the mask for a secret value; `None` and `""` stay as they
/// are, and of a `dsn` text only the passwords are masked.
#[must_use]
pub fn mask_value(key: &str, value: &Value) -> Value {
    match mask_with(|| Ok(lower(key)), value) {
        Ok(masked) => masked,
        // `str.lower` cannot fail.
        Err(_) => Value::from(MASK),
    }
}

/// `is_masked(key, value)` with `key.lower()` given lazily.
fn is_masked_with(key_lower: impl FnOnce() -> Result<String>, value: &Value) -> Result<bool> {
    if py_eq(value, &Value::from(MASK)) {
        return Ok(true);
    }
    Ok(key_lower()? == "dsn" && value.as_str_like().is_some_and(dsn_is_masked))
}

/// `is_masked(key, value)`: whether a secret value is the placeholder the API emits (for
/// a `dsn` text: whether one of its passwords is).
#[must_use]
pub fn is_masked(key: &str, value: &Value) -> bool {
    is_masked_with(|| Ok(lower(key)), value).unwrap_or(false)
}

/// The nesting of a container one level below `depth`, or `RecursionError`.
fn enter(depth: usize) -> Result<usize> {
    if depth >= MAX_NESTING {
        Err(Error::recursion())
    } else {
        Ok(depth + 1)
    }
}

/// `redact(obj)`: a copy of a JSON-like value with every secret masked.
///
/// A value under a secret key is masked unless it is a dict or a list, which is redacted
/// in turn.
///
/// # Errors
///
/// `RecursionError` for dicts and lists nested deeper than [`MAX_NESTING`];
/// `AttributeError` for a secret dict key that is no `str` (`key.lower()`).
pub fn redact(obj: &Value) -> Result<Value> {
    redact_at(obj, 0)
}

fn redact_at(obj: &Value, depth: usize) -> Result<Value> {
    match obj {
        Value::Dict(dict) => {
            let depth = enter(depth)?;
            let mut out = Dict::new();
            for (key, value) in dict.iter() {
                let item = if is_secret_dict_key(key)
                    && !matches!(value, Value::Dict(_) | Value::List(_))
                {
                    mask_with(|| key_lower(key), value)?
                } else {
                    redact_at(value, depth)?
                };
                out.insert(key.clone(), item);
            }
            Ok(Value::Dict(out))
        }
        Value::List(items) => {
            let depth = enter(depth)?;
            Ok(Value::List(
                items
                    .iter()
                    .map(|item| redact_at(item, depth))
                    .collect::<Result<_>>()?,
            ))
        }
        other => Ok(other.clone()),
    }
}

/// `strip_masked(obj)`: a copy without the secret entries whose value is (still) masked,
/// for configuration imports.
///
/// # Errors
///
/// As [`redact`].
pub fn strip_masked(obj: &Value) -> Result<Value> {
    strip_at(obj, 0)
}

fn strip_at(obj: &Value, depth: usize) -> Result<Value> {
    match obj {
        Value::Dict(dict) => {
            let depth = enter(depth)?;
            let mut out = Dict::new();
            for (key, value) in dict.iter() {
                if is_secret_dict_key(key) && is_masked_with(|| key_lower(key), value)? {
                    continue;
                }
                out.insert(key.clone(), strip_at(value, depth)?);
            }
            Ok(Value::Dict(out))
        }
        Value::List(items) => {
            let depth = enter(depth)?;
            Ok(Value::List(
                items
                    .iter()
                    .map(|item| strip_at(item, depth))
                    .collect::<Result<_>>()?,
            ))
        }
        other => Ok(other.clone()),
    }
}
