//! The format parser of `strptime.array_strptime` in pandas 3.1.1: `_validate_fmt`,
//! `_get_format_regex` with pandas' `TimeRE` (CPython 3.13's `_strptime.TimeRE` in the C
//! locale, with `%f` up to nanoseconds, `%N` and `%Z` from `zoneinfo.available_timezones()`)
//! and `_parse_with_format` with its julian-day helpers.
//!
//! The patterns are compiled with `re.IGNORECASE`; [`eos_time::pyre`] gives every letter the
//! characters `sre` matches for it. The compiled patterns are held by format as pandas'
//! `_regex_cache` holds them, which `_get_format_regex` clears when it holds more than five.
//! The `DeprecationWarning` CPython's `TimeRE.pattern` gives for a format with a day of the
//! month and no year is not issued: it comes with each compilation of the format, once
//! until the cache is cleared, so whether it appears depends on the formats the process
//! parsed before.

use std::cell::RefCell;
use std::collections::HashMap;

use eos_time::calendar;
use eos_time::pyre;
use eos_time::pystr;
use eos_time::tz::{self as etz, Tz, ZoneClass};
use regex::{Captures, Regex, RegexBuilder};

use crate::dts::Dts;
use crate::error::{PdError, PdResult};
use crate::todatetime::timezone_directive;
use crate::unit::Reso;
use crate::zone::py_int;

/// The entries of `_strptime.TimeRE()` in the C locale (CPython 3.13.13), with pandas'
/// `f` and `N`; `Z` is built from the zone keys.
const TIME_RE: &[(&str, &str)] = &[
    ("%", r"%"),
    (
        "A",
        r"(?P<A>wednesday|thursday|saturday|tuesday|monday|friday|sunday)",
    ),
    (
        "B",
        r"(?P<B>september|february|november|december|january|october|august|march|april|june|july|may)",
    ),
    ("G", r"(?P<G>\d\d\d\d)"),
    ("H", r"(?P<H>2[0-3]|[0-1]\d|\d| \d)"),
    ("I", r"(?P<I>1[0-2]|0[1-9]|[1-9]| [1-9])"),
    ("M", r"(?P<M>[0-5]\d|\d)"),
    ("N", r"(?P<N>[0-9]{9})"),
    ("OC", ""),
    ("OH", ""),
    ("OI", ""),
    ("OM", ""),
    ("OS", ""),
    ("Od", ""),
    ("Oe", ""),
    ("Om", ""),
    ("Op", r"(?P<p>am|pm)"),
    ("Ow", ""),
    ("Oy", ""),
    ("P", r"(?P<p>am|pm)"),
    ("R", r"(?P<H>2[0-3]|[0-1]\d|\d| \d):(?P<M>[0-5]\d|\d)"),
    ("S", r"(?P<S>6[0-1]|[0-5]\d|\d)"),
    (
        "T",
        r"(?P<H>2[0-3]|[0-1]\d|\d| \d):(?P<M>[0-5]\d|\d):(?P<S>6[0-1]|[0-5]\d|\d)",
    ),
    ("U", r"(?P<U>5[0-3]|[0-4]\d|\d)"),
    ("V", r"(?P<V>5[0-3]|0[1-9]|[1-4]\d|\d)"),
    ("W", r"(?P<W>5[0-3]|[0-4]\d|\d)"),
    (
        "X",
        r"(?P<H>2[0-3]|[0-1]\d|\d| \d):(?P<M>[0-5]\d|\d):(?P<S>6[0-1]|[0-5]\d|\d)",
    ),
    ("Y", r"(?P<Y>\d\d\d\d)"),
    ("a", r"(?P<a>mon|tue|wed|thu|fri|sat|sun)"),
    (
        "b",
        r"(?P<b>jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)",
    ),
    (
        "c",
        r"(?P<a>mon|tue|wed|thu|fri|sat|sun)\s+(?P<b>jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec)\s+(?P<d>3[0-1]|[1-2]\d|0[1-9]|[1-9]| [1-9])\s+(?P<H>2[0-3]|[0-1]\d|\d| \d):(?P<M>[0-5]\d|\d):(?P<S>6[0-1]|[0-5]\d|\d)\s+(?P<Y>\d\d\d\d)",
    ),
    ("d", r"(?P<d>3[0-1]|[1-2]\d|0[1-9]|[1-9]| [1-9])"),
    ("e", r"(?P<d>3[0-1]|[1-2]\d|0[1-9]|[1-9]| [1-9])"),
    ("f", r"(?P<f>[0-9]{1,9})"),
    (
        "j",
        r"(?P<j>36[0-6]|3[0-5]\d|[1-2]\d\d|0[1-9]\d|00[1-9]|[1-9]\d|0[1-9]|[1-9])",
    ),
    ("k", r"(?P<H>2[0-3]|[0-1]\d|\d| \d)"),
    ("l", r"(?P<I>1[0-2]|0[1-9]|[1-9]| [1-9])"),
    ("m", r"(?P<m>1[0-2]|0[1-9]|[1-9])"),
    ("p", r"(?P<p>am|pm)"),
    (
        "r",
        r"(?P<I>1[0-2]|0[1-9]|[1-9]| [1-9]):(?P<M>[0-5]\d|\d):(?P<S>6[0-1]|[0-5]\d|\d)\s+(?P<p>am|pm)",
    ),
    ("u", r"(?P<u>[1-7])"),
    ("w", r"(?P<w>[0-6])"),
    (
        "x",
        r"(?P<m>1[0-2]|0[1-9]|[1-9])/(?P<d>3[0-1]|[1-2]\d|0[1-9]|[1-9]| [1-9])/(?P<y>\d\d)",
    ),
    ("y", r"(?P<y>\d\d)"),
    (
        "z",
        r"(?P<z>[+-]\d\d:?[0-5]\d(:?[0-5]\d(\.\d{1,6})?)?|(?-i:Z))",
    ),
];

/// `LocaleTime().f_weekday`, `a_weekday`, `f_month`, `a_month` in the C locale.
const F_WEEKDAY: [&str; 7] = [
    "monday",
    "tuesday",
    "wednesday",
    "thursday",
    "friday",
    "saturday",
    "sunday",
];
const A_WEEKDAY: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
const F_MONTH: [&str; 13] = [
    "",
    "january",
    "february",
    "march",
    "april",
    "may",
    "june",
    "july",
    "august",
    "september",
    "october",
    "november",
    "december",
];
const A_MONTH: [&str; 13] = [
    "", "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// `re.escape(text)`: a backslash before each of `()[]{}?*+-|^$\.&~#` and whitespace.
fn re_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "()[]{}?*+-|^$\\.&~# \t\n\r\x0b\x0c".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `TimeRE()["Z"]` of pandas: `__seqToRE(zoneinfo.available_timezones(), "Z")`, the keys
/// longest first.
fn zone_pattern() -> String {
    let mut keys = etz_keys();
    keys.sort_by_key(|k| std::cmp::Reverse(k.chars().count()));
    if keys.iter().all(String::is_empty) {
        return String::new();
    }
    let alternatives: Vec<String> = keys.iter().map(|k| re_escape(k)).collect();
    format!("(?P<Z>{})", alternatives.join("|"))
}

fn etz_keys() -> Vec<String> {
    eos_time::tzdb::available_timezones()
}

/// `self[key]` of `TimeRE`: `KeyError(key)` for a key it does not hold.
fn directive(key: &str) -> Option<String> {
    if key == "Z" {
        return Some(zone_pattern());
    }
    TIME_RE
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, p)| (*p).to_owned())
}

/// The error `_get_format_regex` raises for a `KeyError` of `TimeRE.compile`.
fn bad_directive(key: &str, fmt: &str) -> PdError {
    let shown = if key == "\\" { "%" } else { key };
    PdError::value(format!("'{shown}' is a bad directive in format '{fmt}'"))
}

/// `TimeRE.pattern(format)`: the Python pattern of a format.
fn python_pattern(fmt: &str) -> PdResult<String> {
    // re_sub(r"([\\.^$*+?\(\){}\[\]|])", r"\\\1", format)
    let mut escaped = String::with_capacity(fmt.len());
    for c in fmt.chars() {
        if "\\.^$*+?(){}[]|".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    // re_sub(r'\s+', r'\\s+', format)
    let mut spaced = String::with_capacity(escaped.len());
    let mut chars = escaped.chars().peekable();
    while let Some(c) = chars.next() {
        if pystr::is_space(c) {
            while chars.peek().is_some_and(|&n| pystr::is_space(n)) {
                chars.next();
            }
            spaced.push_str(r"\s+");
        } else {
            spaced.push(c);
        }
    }
    // re_sub(r"'", "['ʼ]", format)
    let quoted = spaced.replace('\'', "['\u{2bc}]");
    // re_sub(r'%[-_0^#]*[0-9]*([OE]?\\?.?)', repl, format)
    let chars: Vec<char> = quoted.chars().collect();
    let n = chars.len();
    let mut out = String::with_capacity(quoted.len());
    let mut i = 0;
    while i < n {
        if chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < n && "-_0^#".contains(chars[j]) {
            j += 1;
        }
        while j < n && chars[j].is_ascii_digit() {
            j += 1;
        }
        let start = j;
        if j < n && (chars[j] == 'O' || chars[j] == 'E') {
            j += 1;
        }
        if j < n && chars[j] == '\\' {
            j += 1;
        }
        if j < n && chars[j] != '\n' {
            j += 1;
        }
        let key: String = chars[start..j].iter().collect();
        out.push_str(&directive(&key).ok_or_else(|| bad_directive(&key, fmt))?);
        i = j;
    }
    Ok(out)
}

/// The `regex` crate's form of a Python pattern compiled with `re.IGNORECASE`: group
/// openers `(?P<name>` and the case-sensitive `(?-i:Z)` of `%z` stay, the rest goes through
/// [`pyre::translate`].
///
/// The classes `translate` reads are those of the directive patterns and the `['ʼ]` of a
/// quote, all closed and in the BMP: [`python_pattern`] escapes a `[` or `]` of the
/// format's literal text, and a literal beyond the BMP outside a class is matched by its
/// lowered form, as `sre` does.
///
/// # Errors
///
/// The `NotImplementedError` of [`pyre::translate`] for a chunk it refuses.
fn rust_pattern(py: &str) -> PdResult<String> {
    let mut out = String::with_capacity(py.len() * 2);
    let mut chunk = String::new();
    let flush = |out: &mut String, chunk: &mut String| -> PdResult<()> {
        if !chunk.is_empty() {
            out.push_str(&pyre::translate(chunk, false, true)?);
            chunk.clear();
        }
        Ok(())
    };
    let mut rest = py;
    'scan: while let Some(c) = rest.chars().next() {
        for (opener, close) in [("(?P<", '>'), ("(?-i:", ')')] {
            if let Some(after) = rest.strip_prefix(opener)
                && let Some(end) = after.find(close)
            {
                flush(&mut out, &mut chunk)?;
                out.push_str(opener);
                out.push_str(&after[..=end]);
                rest = &after[end + 1..];
                continue 'scan;
            }
        }
        let mut len = c.len_utf8();
        if c == '\\'
            && let Some(next) = rest[1..].chars().next()
        {
            len += next.len_utf8();
        }
        chunk.push_str(&rest[..len]);
        rest = &rest[len..];
    }
    flush(&mut out, &mut chunk)?;
    Ok(out)
}

/// The compiled pattern of a format: unanchored (`re.search`) and anchored at the start
/// (`re.match`), each built when first asked for.
struct Compiled {
    /// The `regex` crate's pattern ([`rust_pattern`]).
    translated: String,
    /// `[search, match]`.
    regexes: [Option<Regex>; 2],
}

/// `_CACHE_MAX_SIZE` of `strptime.pyx`.
const CACHE_MAX_SIZE: usize = 5;

thread_local! {
    /// The compiled patterns by format (pandas' `_regex_cache`).
    static REGEXES: RefCell<HashMap<String, Compiled>> = RefCell::new(HashMap::new());
}

/// `_validate_fmt(fmt)`.
///
/// # Errors
///
/// The `ValueError` of a format whose directives do not go together.
pub(crate) fn validate_fmt(fmt: &str) -> PdResult<()> {
    let has = |d: &str| fmt.contains(d);
    let weekday = has("%A") || has("%a") || has("%w") || has("%u");
    if has("%W") || has("%U") {
        if !has("%Y") && !has("%y") {
            return Err(PdError::value(
                "Cannot use '%W' or '%U' without day and year",
            ));
        }
        if !has("%A") && !has("%a") && !has("%w") {
            return Err(PdError::value(
                "Cannot use '%W' or '%U' without day and year",
            ));
        }
    } else if has("%Z") && has("%z") {
        return Err(PdError::value("Cannot parse both %Z and %z"));
    } else if has("%j") && has("%G") {
        return Err(PdError::value(
            "Day of the year directive '%j' is not compatible with ISO year directive \
             '%G'. Use '%Y' instead.",
        ));
    } else if has("%G") && (!has("%V") || !weekday) {
        return Err(PdError::value(
            "ISO year directive '%G' must be used with the ISO week directive '%V' and a \
             weekday directive '%A', '%a', '%w', or '%u'.",
        ));
    } else if has("%V") && has("%Y") {
        return Err(PdError::value(
            "ISO week directive '%V' is incompatible with the year directive '%Y'. Use \
             the ISO year '%G' instead.",
        ));
    } else if has("%V") && (!has("%G") || !weekday) {
        return Err(PdError::value(
            "ISO week directive '%V' must be used with the ISO year directive '%G' and a \
             weekday directive '%A', '%a', '%w', or '%u'.",
        ));
    }
    Ok(())
}

/// `_get_format_regex(fmt)`: `TimeRE().compile(fmt)` (`re.IGNORECASE`), anchored at the
/// start for `re.match` (`exact`) or not for `re.search`.
///
/// # Errors
///
/// `ValueError` for a bad directive; `NotImplementedError` for a format that names one
/// group twice (`re.error` in Python) or a pattern [`rust_pattern`] refuses.
pub(crate) fn format_regex(fmt: &str, exact: bool) -> PdResult<Regex> {
    REGEXES.with(|cache| {
        let mut cache = cache.borrow_mut();
        // `if len(_regex_cache) > _CACHE_MAX_SIZE: _regex_cache.clear()`, before the lookup.
        if cache.len() > CACHE_MAX_SIZE {
            cache.clear();
        }
        let translated = match cache.get(fmt) {
            Some(held) => {
                if let Some(regex) = &held.regexes[usize::from(exact)] {
                    return Ok(regex.clone());
                }
                held.translated.clone()
            }
            None => rust_pattern(&python_pattern(fmt)?)?,
        };
        let source = if exact {
            format!(r"\A(?:{translated})")
        } else {
            translated.clone()
        };
        let regex = RegexBuilder::new(&source)
            .size_limit(1 << 28)
            .build()
            .map_err(|e| {
                PdError::not_implemented(format!(
                    "the format {fmt:?} is not ported (its pattern does not compile: {e})"
                ))
            })?;
        // A format whose pattern does not compile is not held, as in pandas.
        let entry = cache.entry(fmt.to_owned()).or_insert_with(|| Compiled {
            translated,
            regexes: [None, None],
        });
        entry.regexes[usize::from(exact)] = Some(regex.clone());
        Ok(regex)
    })
}

/// The formats `REGEXES` holds, sorted.
#[cfg(test)]
fn cached_formats() -> Vec<String> {
    let mut formats: Vec<String> = REGEXES.with(|r| r.borrow().keys().cloned().collect());
    formats.sort();
    formats
}

/// The zone `_parse_with_format` returns.
#[derive(Clone, Debug)]
pub(crate) enum ParsedTz {
    /// `%z`: a `datetime.timezone` of so many seconds.
    Offset(i64),
    /// `%Z`: `zoneinfo.ZoneInfo(name)`.
    Zone(Tz),
}

/// `dict[group_val.lower()]` of the name lookups: `KeyError` for a text the pattern
/// matched case-insensitively that lowers to no name (`"ſep"`).
fn lookup(names: &[&str], text: &str) -> PdResult<i64> {
    let lowered = pystr::lower(text);
    names
        .iter()
        .position(|n| *n == lowered)
        .and_then(|i| i64::try_from(i).ok())
        .ok_or_else(|| PdError::new("KeyError", pystr::repr(&lowered)))
}

/// `datetime.date(year, month, day)`.
fn py_date(year: i64, month: i64, day: i64) -> PdResult<()> {
    calendar::check_date(year, month, day).map_err(PdError::value)
}

/// `date(year, 1, 1).toordinal()`.
fn jan1_ordinal(year: i64) -> PdResult<i64> {
    py_date(year, 1, 1)?;
    Ok(calendar::ymd_to_ordinal(year, 1, 1))
}

/// `date.fromordinal(ordinal)`.
fn from_ordinal(ordinal: i64) -> PdResult<(i64, u32, u32)> {
    if ordinal < 1 {
        return Err(PdError::value("ordinal must be >= 1"));
    }
    let (year, month, day) = calendar::ordinal_to_ymd(ordinal);
    if year > 9999 {
        return Err(PdError::value(format!("year {year} is out of range")));
    }
    Ok((year, month, day))
}

/// `_calc_julian_from_U_or_W(year, week_of_year, day_of_week, week_starts_Mon)`.
fn julian_from_u_or_w(
    year: i64,
    week_of_year: i64,
    day_of_week: i64,
    week_starts_mon: bool,
) -> PdResult<i64> {
    py_date(year, 1, 1)?;
    let mut first_weekday = i64::from(calendar::weekday(year, 1, 1));
    let mut day_of_week = day_of_week;
    if !week_starts_mon {
        first_weekday = (first_weekday + 1) % 7;
        day_of_week = (day_of_week + 1) % 7;
    }
    let week_0_length = (7 - first_weekday) % 7;
    if week_of_year == 0 {
        Ok(1 + day_of_week - first_weekday)
    } else {
        Ok(1 + week_0_length + 7 * (week_of_year - 1) + day_of_week)
    }
}

/// `_calc_julian_from_V(iso_year, iso_week, iso_weekday)`: the year and the julian day.
fn julian_from_v(iso_year: i64, iso_week: i64, iso_weekday: i64) -> PdResult<(i64, i64)> {
    py_date(iso_year, 1, 4)?;
    let correction = i64::from(calendar::weekday(iso_year, 1, 4)) + 1 + 3;
    let mut ordinal = iso_week * 7 + iso_weekday - correction;
    if iso_week == 53 {
        let (y, m, d) = from_ordinal(jan1_ordinal(iso_year)? + ordinal - iso_weekday)?;
        py_date(iso_year + 1, 1, 4)?;
        let now = calendar::ymd_to_ordinal(y, m, d);
        let jan_4th = calendar::ymd_to_ordinal(iso_year + 1, 1, 4);
        if jan_4th - now < 7 {
            return Err(PdError::value(format!(
                "Week 53 does not exist in ISO year {iso_year}."
            )));
        }
    }
    let mut year = iso_year;
    if ordinal < 1 {
        ordinal += jan1_ordinal(year)?;
        year -= 1;
        ordinal -= jan1_ordinal(year)?;
    }
    Ok((year, ordinal))
}

/// The match `_parse_with_format` reads: `re.match` for `exact` (with the check that it
/// covers the string), else `re.search`.
fn find<'h>(val: &'h str, fmt: &str, exact: bool, regex: &Regex) -> PdResult<Captures<'h>> {
    let mismatch = || {
        PdError::value(format!(
            "time data \"{val}\" doesn't match format \"{fmt}\""
        ))
    };
    let found = regex.captures(val).ok_or_else(mismatch)?;
    if exact {
        let end = found.get(0).map_or(0, |m| m.end());
        if end != val.len() {
            return Err(PdError::value(format!(
                "unconverted data remains when parsing with format \"{fmt}\": \"{}\"",
                &val[end..]
            )));
        }
    }
    Ok(found)
}

/// `_parse_with_format(val, fmt, exact, format_regex, ...)`: the fields, the zone of `%z`
/// or `%Z`, and the unit the fraction shows.
///
/// # Errors
///
/// The `ValueError` of a string the format does not match or of a date that does not
/// exist; the `KeyError` of a name lookup and of `ZoneInfo` (pandas does not catch them).
#[allow(clippy::too_many_lines)]
pub(crate) fn parse_with_format(
    val: &str,
    fmt: &str,
    exact: bool,
    regex: &Regex,
) -> PdResult<(Dts, Option<ParsedTz>, Reso)> {
    let found = find(val, fmt, exact, regex)?;
    let mut reso = Reso::S;
    let mut iso_year = -1;
    let mut year = 1900;
    let (mut month, mut day) = (1, 1);
    let (mut hour, mut minute, mut second, mut us, mut ns) = (0, 0, 0, 0, 0);
    let mut tz = None;
    let (mut iso_week, mut week_of_year, mut week_of_year_start) = (-1, -1, -1);
    let (mut weekday, mut julian) = (-1, -1);
    let ampm = found
        .name("p")
        .map(|m| pystr::lower(m.as_str()))
        .unwrap_or_default();
    for name in regex.capture_names().flatten() {
        let Some(group) = found.name(name) else {
            if name == "z" {
                return Err(PdError::value(format!(
                    "time data \"{val}\" doesn't match format \"{fmt}\""
                )));
            }
            continue;
        };
        let text = group.as_str();
        match name {
            "y" => {
                year = py_int(text)?;
                year += if year <= 68 { 2000 } else { 1900 };
            }
            "Y" => year = py_int(text)?,
            "m" => month = py_int(text)?,
            "B" => month = lookup(&F_MONTH, text)?,
            "b" => month = lookup(&A_MONTH, text)?,
            "d" => day = py_int(text)?,
            "H" => hour = py_int(text)?,
            "I" => {
                hour = py_int(text)?;
                if ampm.is_empty() || ampm == "am" {
                    if hour == 12 {
                        hour = 0;
                    }
                } else if ampm == "pm" && hour != 12 {
                    hour += 12;
                }
            }
            "M" => minute = py_int(text)?,
            "S" => second = py_int(text)?,
            "f" => {
                let n = text.chars().count();
                reso = if n <= 3 {
                    Reso::Ms
                } else if n <= 6 {
                    Reso::Us
                } else {
                    Reso::Ns
                };
                let mut padded = text.to_owned();
                padded.extend(std::iter::repeat_n('0', 9 - n.min(9)));
                let v = py_int(&padded)?;
                ns = v % 1000;
                us = v / 1000;
            }
            "N" => {
                reso = Reso::Ns;
                let v = py_int(text)?;
                ns = v % 1000;
                us = v / 1000;
            }
            "A" => weekday = lookup(&F_WEEKDAY, text)?,
            "a" => weekday = lookup(&A_WEEKDAY, text)?,
            "w" => {
                weekday = py_int(text)?;
                weekday = if weekday == 0 { 6 } else { weekday - 1 };
            }
            "j" => julian = py_int(text)?,
            "U" | "W" => {
                week_of_year = py_int(text)?;
                week_of_year_start = if name == "U" { 6 } else { 0 };
            }
            "Z" => tz = Some(ParsedTz::Zone(etz::zone(text, ZoneClass::Stdlib)?)),
            "z" => tz = Some(ParsedTz::Offset(timezone_directive(text)?)),
            "G" => iso_year = py_int(text)?,
            "V" => iso_week = py_int(text)?,
            "u" => weekday = py_int(text)? - 1,
            _ => {}
        }
    }
    if julian == -1 && weekday != -1 {
        if week_of_year != -1 {
            julian = julian_from_u_or_w(year, week_of_year, weekday, week_of_year_start == 0)?;
        } else if iso_year != -1 && iso_week != -1 {
            (year, julian) = julian_from_v(iso_year, iso_week, weekday + 1)?;
        }
    }
    if julian == -1 {
        py_date(year, month, day)?;
    } else {
        let (y, m, d) = from_ordinal(julian - 1 + jan1_ordinal(year)?)?;
        year = y;
        month = i64::from(m);
        day = i64::from(d);
    }
    let small = |v: i64| i32::try_from(v).unwrap_or(0);
    let mut dts = Dts::new(
        year,
        small(month),
        small(day),
        small(hour),
        small(minute),
        small(second),
        small(us),
    );
    dts.ps = small(ns * 1000);
    Ok((dts, tz, reso))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bad_directives_name_the_key_of_the_lookup() {
        let message = |fmt: &str| python_pattern(fmt).map(|_| ()).unwrap_err().message;
        assert_eq!(message("%Y %Q"), "'Q' is a bad directive in format '%Y %Q'");
        assert_eq!(message("%"), "'' is a bad directive in format '%'");
        assert_eq!(message("% d"), "'\\s' is a bad directive in format '% d'");
        assert_eq!(message("%^d"), "'\\^' is a bad directive in format '%^d'");
        assert_eq!(message("%Ex"), "'Ex' is a bad directive in format '%Ex'");
    }

    #[test]
    fn flags_and_widths_are_skipped() {
        let regex = format_regex("%-m/%_d/%04Y", true).unwrap();
        let (dts, _, _) = parse_with_format("3/ 7/2024", "%-m/%_d/%04Y", true, &regex).unwrap();
        assert_eq!((dts.year, dts.month, dts.day), (2024, 3, 7));
    }

    /// `_get_format_regex` clears `_regex_cache` when it holds more than five formats,
    /// before it looks the format up; the key is the format, whatever the anchoring.
    #[test]
    fn the_cache_of_formats_is_cleared_above_five() {
        let sorted = |formats: &[&str]| {
            let mut v: Vec<String> = formats.iter().map(|f| (*f).to_owned()).collect();
            v.sort();
            v
        };
        let five = ["%Y", "%Y-%m", "%Y-%m-%d", "%d.%m.%Y", "%m/%d/%Y"];
        for (k, fmt) in five.iter().enumerate() {
            format_regex(fmt, k % 2 == 0).unwrap();
        }
        // Five held: a held format with the other anchoring is found, nothing cleared.
        format_regex("%Y", false).unwrap();
        assert_eq!(cached_formats(), sorted(&five));
        format_regex("%H:%M", true).unwrap();
        let six = [five.as_slice(), &["%H:%M"]].concat();
        assert_eq!(cached_formats(), sorted(&six));
        // Six held: the next lookup clears them, of a held format too.
        format_regex("%Y", true).unwrap();
        assert_eq!(cached_formats(), ["%Y"]);
        // A format that does not compile is not held.
        assert!(format_regex("%Y %Q", true).is_err());
        assert_eq!(cached_formats(), ["%Y"]);
    }

    #[test]
    fn ignore_case_takes_the_extra_cases_of_sre() {
        let regex = format_regex("%d %B %Y", true).unwrap();
        let err =
            parse_with_format("1 \u{17f}eptember 2024", "%d %B %Y", true, &regex).unwrap_err();
        assert_eq!(err.class, "KeyError");
        assert_eq!(err.message, "'\u{17f}eptember'");
    }
}
