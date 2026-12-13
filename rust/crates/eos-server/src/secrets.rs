//! `server/rest/secrets.py`: keeps the secrets of the configuration out of REST responses.
//!
//! The configuration holds credentials (access tokens, API keys, a Home Assistant token).
//! The REST API has no authentication, so every configuration response is redacted, and a
//! masked value that comes back (an export imported again, a client that writes back what
//! it read) leaves the stored secret unchanged.
//!
//! The values are [`Value`] trees (`jsonable_encoder` output, request bodies, model dumps).
//! [`redact`] and [`strip_masked`] return new trees and never change their input. The
//! reference recurses once per nested dict or list and raises `RecursionError` where its
//! 1000 Python frames run out; this port walks with a stack of its own on the heap and
//! counts the frames the reference would use, as called by the REST handlers of the
//! reference server ([`REDACT_FRAMES`], [`STRIP_FRAMES`]). `str()` of a dict key that is a
//! tuple walks `repr` in C, which CPython bounds separately ([`REPR_LEVELS`]). Leaves
//! (tuples, sets, ...), which the reference returns as they are, are copied without
//! recursion. Two limits remain from eos-pydantic: building a [`Dict`] compares each new
//! key with the earlier ones by [`py_eq`], which recurses as deep as two keys agree, so a
//! dict of two keys nested deeper than [`KEY_NESTING`] (the private attributes of a model
//! key counted) is refused before it is built; and dropping a [`Value`] recurses, so the
//! caller drops a result as deep as its input as it drops the input. The levels and frames
//! of the `str` and `repr` of extension objects (dates, zones, paths) are not counted, so
//! such a key near the limits is refused ([`EXT_LEVELS`]).
//!
//! The three DSN patterns of the reference use look-around, which the `regex` crate (and
//! so `eos_time::pyre`) cannot express. They are written out here as matchers with the
//! semantics of Python's `re` (`sre` of CPython 3.13, backtracking included, see each
//! matcher); `rust/PORTING.md` lists the cases that prove them.

use eos_pydantic::value::{Dict, EnumKind, Int, ModelInstance, Value, py_eq};

use crate::error::{Error, Result};

/// `MASK`.
pub const MASK: &str = "***";

/// The Python frames [`redact`] may use, its own call the first: the 1000 of CPython's
/// default recursion limit less the six below it in the reference server (`_bootstrap`,
/// `_bootstrap_inner`, anyio's `WorkerThread.run`, `_run_sync_endpoint`, the endpoint and
/// `_config_response`).
///
/// A dict or list is one frame, what it holds one more: 993 nested dicts around a leaf
/// are copied, 994 raise `RecursionError`. A script calling the reference directly has
/// fewer frames below and reaches a few levels deeper; where the reference stops depends
/// on its caller, this port stops where the server's handlers do.
pub const REDACT_FRAMES: usize = 994;

/// The Python frames [`strip_masked`] may use: as [`REDACT_FRAMES`], but the endpoints call
/// it directly (five frames below).
pub const STRIP_FRAMES: usize = 995;

/// The levels of nested `repr` calls in C (`Py_C_RECURSION_LIMIT` of CPython 3.13 is
/// 10000) left below the server's handlers: a tuple of tuples around a leaf is one level
/// each, so a dict key of 9994 nested tuples is read and one of 9995 raises
/// `RecursionError("maximum recursion depth exceeded while getting the repr of an object")`.
pub const REPR_LEVELS: usize = 9994;

/// The C levels of `repr` below [`REPR_LEVELS`] inside which a dict key may hold an
/// extension object (a date, time, duration, zone, path, UUID).
///
/// The `str` and `repr` of these objects run C levels and Python frames of their own that
/// differ by class and by value: measured with CPython 3.13 from 0 (a stdlib `date`) to 10
/// levels (a pendulum `Interval`) and 0 to 10 frames (an EOS `Time`), a named `timezone`
/// one level more than `timezone.utc`. This port does not count them. A key that holds
/// one deeper than `REPR_LEVELS - EXT_LEVELS` levels of `repr`, or in a dict walked within
/// [`EXT_FRAMES`] frames of the limit, raises `NotImplementedError`: there Python's
/// outcome depends on what the port does not model, above it Python returns.
pub const EXT_LEVELS: usize = 100;

/// The Python frames below the limit of the walk inside which a dict key may hold an
/// extension object (see [`EXT_LEVELS`]).
pub const EXT_FRAMES: usize = 50;

/// `sys.get_int_max_str_digits()` of CPython's default settings.
const INT_MAX_STR_DIGITS: usize = 4300;

/// The nesting of dict keys up to which two keys of one dict may be compared.
///
/// [`Dict::insert`] compares each new key with the earlier ones by [`py_eq`], which
/// recurses as deep as the two keys agree: about 500 bytes of stack a level unoptimized,
/// so 2 MiB overflow between 3000 and 4500 levels. Python compares keys only where their
/// hashes collide, and returns both entries of such a dict. A dict that would hold two keys
/// nested deeper than this (counted over all that `py_eq` compares: items, keys and values,
/// the value of an enum member, the fields, extra and private attributes of a model)
/// raises `NotImplementedError` instead, not ported until eos-pydantic inserts unique keys
/// without comparing them (`Dict::push_unique`, see `rust/PORTING.md`).
pub const KEY_NESTING: usize = 500;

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

/// `str(int)`, which CPython refuses beyond [`INT_MAX_STR_DIGITS`] digits (the sign not
/// counted).
fn int_str(int: &Int) -> Result<String> {
    // Every int of 14300 bits or more has more than 4304 digits: no need to write it out.
    if let Int::Big(big) = int
        && big.bits() >= 14_300
    {
        return Err(Error::int_digits());
    }
    let text = int.to_string();
    if text.trim_start_matches('-').len() > INT_MAX_STR_DIGITS {
        return Err(Error::int_digits());
    }
    Ok(text)
}

/// The frame `frame` of a Python call: `RecursionError` beyond the frames available.
fn enter_frame(frame: usize, frames: usize) -> Result<()> {
    if frame > frames {
        Err(Error::recursion())
    } else {
        Ok(())
    }
}

/// What CPython is doing when a check of its C recursion fails: the end of the message.
#[derive(Clone, Copy)]
enum Doing {
    /// `PyObject_Repr`.
    Repr,
    /// Calling a function from C.
    Call,
    /// Entering the evaluation loop.
    Eval,
}

/// A check of CPython's C recursion at `level` levels of `repr`.
fn enter_level(level: usize, doing: Doing) -> Result<()> {
    if level <= REPR_LEVELS {
        return Ok(());
    }
    Err(match doing {
        Doing::Repr => Error::recursion_while(" while getting the repr of an object"),
        Doing::Call => Error::recursion_while(" while calling a Python object"),
        Doing::Eval => Error::recursion(),
    })
}

/// The refusal of an extension object in a dict key whose `str` or `repr` runs at `level`
/// and `frame` (see [`EXT_LEVELS`]).
fn enter_ext(level: usize, frame: usize, frames: usize) -> Result<()> {
    if level + EXT_LEVELS > REPR_LEVELS || frame.saturating_add(EXT_FRAMES) > frames {
        return Err(Error::not_ported(format!(
            "an extension object in a dict key within {EXT_LEVELS} levels or {EXT_FRAMES} \
             frames of the recursion limits is not ported"
        )));
    }
    Ok(())
}

/// The checks of `repr(member)` of an enum member at `level` (`Enum.__repr__`, a Python
/// frame at `frame + 1`), as CPython 3.13 makes them, up to the call of the value's repr.
fn enter_enum_repr(level: usize, frame: usize, frames: usize) -> Result<()> {
    enter_level(level + 1, Doing::Eval)?;
    enter_level(level + 2, Doing::Eval)?;
    enter_frame(frame + 1, frames)?;
    enter_level(level + 3, Doing::Call)
}

/// The checks of `repr(model)` or `str(model)` at `level` (`BaseModel.__repr__`,
/// `__repr_str__` and its generator: three Python frames), up to the repr of a field.
fn enter_model_repr(level: usize, frame: usize, frames: usize) -> Result<()> {
    enter_level(level + 1, Doing::Eval)?;
    enter_level(level + 2, Doing::Eval)?;
    enter_frame(frame + 2, frames)?;
    enter_level(level + 3, Doing::Call)?;
    enter_level(level + 4, Doing::Eval)?;
    enter_level(level + 5, Doing::Eval)?;
    enter_frame(frame + 3, frames)?;
    enter_level(level + 6, Doing::Call)
}

/// The values whose repr `repr(model)` shows (`BaseModel.__repr_args__`): the entries of
/// `__dict__` that are fields with `repr` (not `Field(repr=False)`), then the extra. The
/// computed fields, which it shows last, are not walked (see `rust/PORTING.md`).
fn model_values(model: &ModelInstance) -> impl Iterator<Item = &Value> {
    model
        .dict
        .iter()
        .filter(|(name, _)| {
            model
                .class
                .field(name)
                .is_some_and(|field| field.field.repr)
        })
        .chain(model.extra.iter().flatten())
        .map(|(_, value)| value)
}

/// What `repr(value)` raises, walked without recursion in the order CPython 3.13 writes
/// it: `RecursionError` where the levels of C (one per tuple, list or dict, two per set,
/// more for enum members and models, measured) or the Python frames of `__repr__` methods
/// run out, `ValueError` for an int of more than 4300 digits. The text itself is not
/// needed: a tuple, set, list, dict or model never reads as a secret name.
///
/// The `__repr__` of an extension object (a path, a date) counts no levels or frames
/// here; near the limits it is refused ([`EXT_LEVELS`]).
fn check_repr(root: &Value, frame: usize, frames: usize) -> Result<()> {
    let mut todo: Vec<(&Value, usize, usize)> = vec![(root, 0, frame)];
    while let Some((value, level, frame)) = todo.pop() {
        enter_level(level, Doing::Repr)?;
        match value {
            Value::Tuple(items) | Value::List(items) => {
                todo.extend(items.iter().rev().map(|item| (item, level + 1, frame)));
            }
            Value::Set(items) | Value::FrozenSet(items) if !items.is_empty() => {
                // `repr` of the set writes `repr` of a list of its items.
                enter_level(level + 1, Doing::Repr)?;
                todo.extend(items.iter().rev().map(|item| (item, level + 2, frame)));
            }
            Value::Dict(dict) => {
                let pairs: Vec<(&Value, &Value)> = dict.iter().collect();
                for (key, item) in pairs.into_iter().rev() {
                    todo.push((item, level + 1, frame));
                    todo.push((key, level + 1, frame));
                }
            }
            Value::Int(int) => {
                int_str(int)?;
            }
            Value::Exception(_) => enter_level(level + 1, Doing::Repr)?,
            Value::Enum(member) => {
                enter_enum_repr(level, frame, frames)?;
                match (member.class.kind, member.value()) {
                    // `repr(value)`.
                    (EnumKind::Plain, inner) => todo.push((inner, level + 4, frame + 1)),
                    // `int.__repr__(value)`.
                    (EnumKind::IntEnum | EnumKind::IntMixin, Value::Int(int)) => {
                        int_str(int)?;
                    }
                    // `str.__repr__(value)`.
                    _ => {}
                }
            }
            Value::Model(model) => {
                enter_model_repr(level, frame, frames)?;
                let values: Vec<&Value> = model_values(model).collect();
                todo.extend(
                    values
                        .into_iter()
                        .rev()
                        .map(|item| (item, level + 6, frame + 3)),
                );
            }
            Value::Ext(_) => enter_ext(level, frame, frames)?,
            _ => {}
        }
    }
    Ok(())
}

/// `is_secret_key(key)` of a dict key, `is_secret_key` running at `frame`: `str(key)`
/// with what it raises, then the test of the name.
///
/// A `str` and a `StrEnum` member are their text, an `IntEnum` member its int, another
/// enum member `Class.NAME` (`Enum.__str__`, one Python frame more), an exception its
/// message, an extension object its `str`. `None`, bools, floats and bytes never read as
/// a secret name; for a tuple, set, list, dict or model only what `repr` raises counts.
fn is_secret_dict_key(key: &Value, frame: usize, frames: usize) -> Result<bool> {
    let text = match key {
        Value::Str(text) => return Ok(is_secret_key(text)),
        Value::Enum(member) => match (member.class.kind, member.value()) {
            (EnumKind::StrEnum, value) => value.as_str_like().unwrap_or("").to_owned(),
            (EnumKind::IntEnum, Value::Int(int)) => int_str(int)?,
            (EnumKind::IntEnum, _) => return Ok(false),
            (EnumKind::Plain | EnumKind::StrMixin | EnumKind::IntMixin, _) => {
                enter_frame(frame + 1, frames)?;
                format!("{}.{}", member.class.name, member.name())
            }
        },
        Value::Int(int) => int_str(int)?,
        Value::Exception(error) => error.message.clone(),
        Value::Ext(ext) => {
            enter_ext(0, frame, frames)?;
            ext.0.try_str().map_err(|error| Error::raised(&error))?
        }
        Value::None | Value::Bool(_) | Value::Float(_) | Value::Bytes(_) => return Ok(false),
        compound => {
            check_repr(compound, frame, frames)?;
            return Ok(false);
        }
    };
    Ok(is_secret_key(&text))
}

/// `key.lower()` of a dict key: only a `str` (also a str enum member) has it.
fn key_lower(key: &Value) -> Result<String> {
    key.as_str_like().map(lower).ok_or_else(|| {
        Error::attribute(format!(
            "'{}' object has no attribute 'lower'",
            class_name(key)
        ))
    })
}

/// The name of a value's class as CPython's `AttributeError` writes it (`tp_name`): the
/// types written in C carry their module, which `type_name` (pydantic's `input_type`)
/// leaves out.
fn class_name(value: &Value) -> String {
    let name = value.type_name();
    if !matches!(value, Value::Ext(_)) {
        return name;
    }
    match name.as_str() {
        "datetime" | "date" | "time" | "timedelta" | "timezone" => format!("datetime.{name}"),
        "ZoneInfo" => "zoneinfo.ZoneInfo".to_owned(),
        "TzInfo" => "pydantic_core._pydantic_core.TzInfo".to_owned(),
        _ => name,
    }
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
/// reference, golden case `server/secrets/mask_value_each`).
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
/// each pattern in turn, each on the result of the one before; and whether the lambda ran.
fn mask_dsn(text: &str) -> (String, bool) {
    let mut s: Vec<char> = text.chars().collect();
    let mut called = false;
    for pattern in DSN_PASSWORDS {
        let hits = find_all(&s, pattern);
        if hits.is_empty() {
            continue;
        }
        called = true;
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
    (s.into_iter().collect(), called)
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

/// `mask_value(key, value)` running at `frame`.
///
/// `value == ""` of a model is `BaseModel.__eq__`, one frame more; so is the lambda of
/// `re.sub` where a pattern matches.
fn mask_at(key: &Value, value: &Value, frame: usize, frames: usize) -> Result<Value> {
    if matches!(value, Value::None) {
        return Ok(Value::None);
    }
    if matches!(value, Value::Model(_)) {
        enter_frame(frame + 1, frames)?;
    }
    if py_eq(value, &Value::from("")) {
        return copy(value);
    }
    if key_lower(key)? == "dsn"
        && let Some(text) = value.as_str_like()
    {
        let (masked, called) = mask_dsn(text);
        if called {
            enter_frame(frame + 1, frames)?;
        }
        return Ok(Value::Str(masked));
    }
    Ok(Value::from(MASK))
}

/// `mask_value(key, value)`: the mask for a secret value; `None` and `""` stay as they
/// are, and of a `dsn` text only the passwords are masked.
#[must_use]
pub fn mask_value(key: &str, value: &Value) -> Value {
    match mask_at(&Value::from(key), value, 1, usize::MAX) {
        Ok(masked) => masked,
        // `str.lower` cannot fail and no frames run out.
        Err(_) => Value::from(MASK),
    }
}

/// `is_masked(key, value)` running at `frame`: `value == MASK` of a model and the
/// generator over the matches each run one frame more.
fn masked_at(key: &Value, value: &Value, frame: usize, frames: usize) -> Result<bool> {
    if matches!(value, Value::Model(_)) {
        enter_frame(frame + 1, frames)?;
    }
    if py_eq(value, &Value::from(MASK)) {
        return Ok(true);
    }
    if key_lower(key)? != "dsn" {
        return Ok(false);
    }
    let Some(text) = value.as_str_like() else {
        return Ok(false);
    };
    enter_frame(frame + 1, frames)?;
    Ok(dsn_is_masked(text))
}

/// `is_masked(key, value)`: whether a secret value is the placeholder the API emits (for
/// a `dsn` text: whether one of its passwords is).
#[must_use]
pub fn is_masked(key: &str, value: &Value) -> bool {
    masked_at(&Value::from(key), value, 1, usize::MAX).unwrap_or(false)
}

/// `redact(obj)`: a copy of a JSON-like value with every secret masked.
///
/// A value under a secret key is masked unless it is a dict or a list, which is redacted
/// in turn.
///
/// # Errors
///
/// `RecursionError` where the reference runs out of frames below the server's handlers
/// ([`REDACT_FRAMES`]) or `repr` of a dict key runs out of C levels ([`REPR_LEVELS`]);
/// `ValueError` for a dict key that is an int of more than 4300 digits; `AttributeError`
/// for a secret dict key that is no `str` (`key.lower()`); `NotImplementedError` for a
/// dict that holds two keys nested deeper than [`KEY_NESTING`].
pub fn redact(obj: &Value) -> Result<Value> {
    walk(obj, Walk::Redact, REDACT_FRAMES)
}

/// `strip_masked(obj)`: a copy without the secret entries whose value is (still) masked,
/// for configuration imports.
///
/// # Errors
///
/// As [`redact`], with the frames of [`STRIP_FRAMES`].
pub fn strip_masked(obj: &Value) -> Result<Value> {
    walk(obj, Walk::Strip, STRIP_FRAMES)
}

/// The function a walk runs.
#[derive(Clone, Copy)]
enum Walk {
    Redact,
    Strip,
}

/// A dict or list being copied: the frame of its call and what is done of it.
struct Level<'a> {
    frame: usize,
    items: Items<'a>,
}

enum Items<'a> {
    Dict {
        pairs: Vec<(&'a Value, &'a Value)>,
        next: usize,
        key: Option<&'a Value>,
        out: Keyed,
    },
    List {
        items: std::slice::Iter<'a, Value>,
        out: Vec<Value>,
    },
}

/// What a level asks for next.
enum Step<'a> {
    /// The copy of this value, called at this frame.
    Descend(&'a Value, usize),
    /// Nothing: the level is copied.
    Done,
}

impl<'a> Level<'a> {
    fn open(value: &'a Value, frame: usize) -> Option<Self> {
        let items = match value {
            Value::Dict(dict) => Items::Dict {
                pairs: dict.iter().collect(),
                next: 0,
                key: None,
                out: Keyed::default(),
            },
            Value::List(items) => Items::List {
                items: items.iter(),
                out: Vec::with_capacity(items.len()),
            },
            _ => return None,
        };
        Some(Self { frame, items })
    }

    /// The next item that needs a copy of its own; the entries a secret key decides on
    /// are done here.
    fn step(&mut self, walk: Walk, frames: usize) -> Result<Step<'a>> {
        let frame = self.frame + 1;
        match &mut self.items {
            Items::Dict {
                pairs,
                next,
                key: pending,
                out,
            } => {
                while let Some(&(key, value)) = pairs.get(*next) {
                    *next += 1;
                    // `is_secret_key(key)`.
                    enter_frame(frame, frames)?;
                    let secret = is_secret_dict_key(key, frame, frames)?;
                    match walk {
                        Walk::Redact
                            if secret && !matches!(value, Value::Dict(_) | Value::List(_)) =>
                        {
                            let masked = mask_at(key, value, frame, frames)?;
                            out.insert(copy(key)?, masked)?;
                            continue;
                        }
                        Walk::Strip if secret && masked_at(key, value, frame, frames)? => {
                            continue;
                        }
                        _ => {}
                    }
                    *pending = Some(key);
                    return Ok(Step::Descend(value, frame));
                }
                Ok(Step::Done)
            }
            Items::List { items, .. } => match items.next() {
                Some(item) => {
                    enter_frame(frame, frames)?;
                    Ok(Step::Descend(item, frame))
                }
                None => Ok(Step::Done),
            },
        }
    }

    /// Takes the copy of the item [`Level::step`] asked for.
    fn put(&mut self, value: Value) -> Result<()> {
        match &mut self.items {
            Items::Dict { key, out, .. } => match key.take() {
                Some(key) => match copy(key) {
                    Ok(key) => out.insert(key, value),
                    Err(error) => {
                        discard(value);
                        Err(error)
                    }
                },
                None => {
                    discard(value);
                    Ok(())
                }
            },
            Items::List { out, .. } => {
                out.push(value);
                Ok(())
            }
        }
    }

    fn finish(self) -> Value {
        match self.items {
            Items::Dict { out, .. } => Value::Dict(out.dict),
            Items::List { out, .. } => Value::List(out),
        }
    }
}

/// `redact` or `strip_masked` with a stack of levels on the heap; what is copied so far
/// is dropped without recursion if the walk fails.
fn walk(obj: &Value, walk: Walk, frames: usize) -> Result<Value> {
    let Some(top) = Level::open(obj, 1) else {
        return copy(obj);
    };
    let mut levels = vec![top];
    let outcome = walk_levels(&mut levels, walk, frames);
    for level in levels {
        discard(level.finish());
    }
    outcome
}

fn walk_levels<'a>(levels: &mut Vec<Level<'a>>, walk: Walk, frames: usize) -> Result<Value> {
    while let Some(level) = levels.last_mut() {
        match level.step(walk, frames)? {
            Step::Descend(value, frame) => match Level::open(value, frame) {
                Some(inner) => levels.push(inner),
                None => level.put(copy(value)?)?,
            },
            Step::Done => {
                let Some(done) = levels.pop() else {
                    break;
                };
                let copied = done.finish();
                match levels.last_mut() {
                    Some(parent) => parent.put(copied)?,
                    None => return Ok(copied),
                }
            }
        }
    }
    // Not reached: the outermost level returns its copy when it is done.
    Ok(Value::None)
}

// ------------------------------------------------------------------ copies without recursion

/// The kind of a container being copied by [`copy`].
enum Shape<'a> {
    List,
    Tuple,
    Set,
    FrozenSet,
    /// Keys and values in turn.
    Dict,
    /// The values of `__dict__`, the extra and the private attributes in turn.
    Model(&'a ModelInstance),
}

/// A dict being built: [`Dict::insert`] with the check of [`KEY_NESTING`].
#[derive(Default)]
struct Keyed {
    dict: Dict,
    /// Whether a key nested deeper than [`KEY_NESTING`] is in.
    deep_key: bool,
}

impl Keyed {
    fn insert(&mut self, key: Value, value: Value) -> Result<()> {
        if nesting(&key) > KEY_NESTING {
            if self.deep_key {
                discard(key);
                discard(value);
                return Err(Error::not_ported(format!(
                    "a dict of two keys nested deeper than {KEY_NESTING} levels is not ported"
                )));
            }
            self.deep_key = true;
        }
        self.dict.insert(key, value);
        Ok(())
    }
}

/// The nesting of containers in a value, counted without recursion, over all that
/// [`py_eq`] compares: a member of an enum holds its value, a model its fields, its extra
/// and its private attributes (`model_eq`).
fn nesting(value: &Value) -> usize {
    let mut deepest = 0;
    let mut todo = vec![(value, 0)];
    while let Some((value, depth)) = todo.pop() {
        deepest = deepest.max(depth);
        match value {
            Value::List(items)
            | Value::Tuple(items)
            | Value::Set(items)
            | Value::FrozenSet(items) => todo.extend(items.iter().map(|item| (item, depth + 1))),
            Value::Dict(dict) => {
                todo.extend(
                    dict.iter()
                        .flat_map(|(k, v)| [(k, depth + 1), (v, depth + 1)]),
                );
            }
            Value::Model(model) => todo.extend(
                model
                    .dict
                    .iter()
                    .chain(model.extra.iter().flatten())
                    .chain(model.private.iter().flatten())
                    .map(|(_, v)| (v, depth + 1)),
            ),
            Value::Enum(member) => todo.push((member.value(), depth + 1)),
            _ => {}
        }
    }
    deepest
}

/// `value.clone()` without recursion; Python returns the same object.
///
/// # Errors
///
/// `NotImplementedError` for a dict inside that holds two keys nested deeper than
/// [`KEY_NESTING`].
fn copy(value: &Value) -> Result<Value> {
    let Some(top) = copy_open(value) else {
        return Ok(value.clone());
    };
    let mut todo = vec![top];
    let outcome = copy_levels(&mut todo);
    for (_, _, out) in todo {
        out.into_iter().for_each(discard);
    }
    outcome
}

fn copy_levels(todo: &mut Vec<Open<'_>>) -> Result<Value> {
    while let Some((_, items, out)) = todo.last_mut() {
        match items.next() {
            Some(item) => match copy_open(item) {
                Some(inner) => todo.push(inner),
                None => out.push(item.clone()),
            },
            None => {
                let Some((shape, _, out)) = todo.pop() else {
                    break;
                };
                let copied = copy_finish(shape, out)?;
                match todo.last_mut() {
                    Some((_, _, parent)) => parent.push(copied),
                    None => return Ok(copied),
                }
            }
        }
    }
    // Not reached: the outermost container returns its copy.
    Ok(Value::None)
}

type Open<'a> = (Shape<'a>, std::vec::IntoIter<&'a Value>, Vec<Value>);

/// A container to copy: its shape and the values it holds; `None` for a value whose
/// `clone` does not recurse.
fn copy_open(value: &Value) -> Option<Open<'_>> {
    let (shape, items): (Shape<'_>, Vec<&Value>) = match value {
        Value::List(items) => (Shape::List, items.iter().collect()),
        Value::Tuple(items) => (Shape::Tuple, items.iter().collect()),
        Value::Set(items) => (Shape::Set, items.iter().collect()),
        Value::FrozenSet(items) => (Shape::FrozenSet, items.iter().collect()),
        Value::Dict(dict) => (
            Shape::Dict,
            dict.iter().flat_map(|(key, item)| [key, item]).collect(),
        ),
        Value::Model(model) => (
            Shape::Model(model),
            model
                .dict
                .iter()
                .chain(model.extra.iter().flatten())
                .chain(model.private.iter().flatten())
                .map(|(_, item)| item)
                .collect(),
        ),
        _ => return None,
    };
    let count = items.len();
    Some((shape, items.into_iter(), Vec::with_capacity(count)))
}

fn copy_finish(shape: Shape<'_>, out: Vec<Value>) -> Result<Value> {
    Ok(match shape {
        Shape::List => Value::List(out),
        Shape::Tuple => Value::Tuple(out),
        Shape::Set => Value::Set(out),
        Shape::FrozenSet => Value::FrozenSet(out),
        Shape::Dict => {
            let mut dict = Keyed::default();
            let mut items = out.into_iter();
            while let (Some(key), Some(item)) = (items.next(), items.next()) {
                if let Err(error) = dict.insert(key, item) {
                    items.for_each(discard);
                    discard(Value::Dict(dict.dict));
                    return Err(error);
                }
            }
            Value::Dict(dict.dict)
        }
        Shape::Model(model) => {
            let mut items = out.into_iter();
            let mut named = |pairs: &[(String, Value)]| -> Vec<(String, Value)> {
                pairs
                    .iter()
                    .map(|(name, _)| (name.clone(), items.next().unwrap_or(Value::None)))
                    .collect()
            };
            let dict = named(&model.dict);
            let extra = model.extra.as_deref().map(&mut named);
            let private = model.private.as_deref().map(&mut named);
            Value::Model(Box::new(ModelInstance {
                class: model.class.clone(),
                dict,
                fields_set: model.fields_set.clone(),
                extra,
                private,
            }))
        }
    })
}

/// Drops a value without recursion.
fn discard(value: Value) {
    let mut todo = vec![value];
    while let Some(value) = todo.pop() {
        match value {
            Value::List(items)
            | Value::Tuple(items)
            | Value::Set(items)
            | Value::FrozenSet(items) => todo.extend(items),
            Value::Dict(dict) => {
                for (key, item) in dict.into_pairs() {
                    todo.push(key);
                    todo.push(item);
                }
            }
            Value::Model(model) => {
                let ModelInstance {
                    dict,
                    extra,
                    private,
                    ..
                } = *model;
                todo.extend(
                    dict.into_iter()
                        .chain(extra.into_iter().flatten())
                        .chain(private.into_iter().flatten())
                        .map(|(_, item)| item),
                );
            }
            _ => {}
        }
    }
}
