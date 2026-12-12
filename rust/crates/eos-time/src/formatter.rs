//! pendulum's `Formatter` (`pendulum/formatting/formatter.py`) in the English locale
//! (`pendulum/locales/en/locale.py`, `pendulum/locales/en/custom.py`): `format` of
//! date-times and times, and the `parse` behind `pendulum.from_format` with every token of
//! `_TOKENS`: the tokens pendulum reads, and its errors for the others (`Unsupported token`,
//! the `AttributeError` of tokens without translations, the `KeyError` of `Y`, the
//! `re.PatternError` of a token used twice). Other locales are not ported: EOS never sets one.

use std::sync::LazyLock;

use regex::Regex;

use crate::calendar;
use crate::datetime::{DateTime, DtClass, Time, Units};
use crate::error::{Kind, PyError, PyResult};
use crate::pyint::BigInt;
use crate::pyre;
use crate::pystr;
use crate::timedelta::TimeDelta;
use crate::tz::{self, TzArg};

const TOKENS: &str = concat!(
    r"\[([^\[]*)\]|\\(.)|",
    "(",
    "Mo|MM?M?M?",
    "|Do|DDDo|DD?D?D?|ddd?d?|do?|eo?",
    "|E{1,4}",
    "|w[o|w]?|W[o|W]?|Qo?",
    "|YYYY|YY|Y",
    "|gg(ggg?)?|GG(GGG?)?",
    "|a|A",
    "|hh?|HH?|kk?",
    "|mm?|ss?|S{1,9}",
    "|x|X",
    "|zz?|ZZ?",
    "|LTS|LT|LL?L?L?",
    ")"
);

static FORMAT_RE: LazyLock<PyResult<Regex>> = LazyLock::new(|| pyre::compile(TOKENS, false, false));

/// English month names, `translations.months.wide` / `.abbreviated` (index 1..=12).
pub const MONTHS_WIDE: [&str; 13] = [
    "",
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
/// Abbreviated month names.
pub const MONTHS_ABBREVIATED: [&str; 13] = [
    "", "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// `translations.days.wide`, Monday first (pendulum's `day_of_week`).
pub const DAYS_WIDE: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];
/// Abbreviated day names.
pub const DAYS_ABBREVIATED: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
/// Short day names.
pub const DAYS_SHORT: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];
/// `translations.week_data.first_day`.
const FIRST_DAY: i64 = 6;

/// `locale.ordinalize(n)` (English).
pub fn ordinalize(n: i64) -> String {
    let (m10, m100) = (crate::pyint::modulo(n, 10), crate::pyint::modulo(n, 100));
    let suffix = if m10 == 3 && m100 != 13 {
        "rd"
    } else if m10 == 1 && m100 != 11 {
        "st"
    } else if m10 == 2 && m100 != 12 {
        "nd"
    } else {
        "th"
    };
    format!("{n}{suffix}")
}

/// What `format` formats: a pendulum `DateTime` or a `Time`.
#[derive(Clone, Copy)]
pub enum Target<'a> {
    /// A date-time.
    DateTime(&'a DateTime),
    /// A time (pendulum's or `datetimeutil.Time`, both named `Time`).
    Time(&'a Time),
}

fn no_attr(name: &str) -> PyError {
    PyError::new(
        Kind::AttributeError,
        format!("'Time' object has no attribute '{name}'"),
    )
}

impl Target<'_> {
    fn dt(&self, attr: &str) -> PyResult<&DateTime> {
        match self {
            Target::DateTime(d) => Ok(d),
            Target::Time(_) => Err(no_attr(attr)),
        }
    }
    fn year(&self) -> PyResult<i64> {
        Ok(self.dt("year")?.n.year)
    }
    fn month(&self) -> PyResult<i64> {
        Ok(i64::from(self.dt("month")?.n.month))
    }
    fn day(&self) -> PyResult<i64> {
        Ok(i64::from(self.dt("day")?.n.day))
    }
    fn day_of_week(&self) -> PyResult<i64> {
        Ok(i64::from(self.dt("day_of_week")?.n.weekday()))
    }
    fn day_of_year(&self) -> PyResult<i64> {
        let d = self.dt("day_of_year")?;
        Ok(i64::from(calendar::day_of_year(
            d.n.year, d.n.month, d.n.day,
        )))
    }
    fn quarter(&self) -> PyResult<i64> {
        let m = self.dt("quarter")?.n.month;
        Ok(i64::from(m.div_ceil(3)))
    }
    fn hour(&self) -> i64 {
        match self {
            Target::DateTime(d) => i64::from(d.n.hour),
            Target::Time(t) => i64::from(t.hour),
        }
    }
    fn minute(&self) -> i64 {
        match self {
            Target::DateTime(d) => i64::from(d.n.minute),
            Target::Time(t) => i64::from(t.minute),
        }
    }
    fn second(&self) -> i64 {
        match self {
            Target::DateTime(d) => i64::from(d.n.second),
            Target::Time(t) => i64::from(t.second),
        }
    }
    fn microsecond(&self) -> i64 {
        match self {
            Target::DateTime(d) => i64::from(d.n.microsecond),
            Target::Time(t) => i64::from(t.microsecond),
        }
    }
    fn has_tz(&self) -> bool {
        match self {
            Target::DateTime(d) => d.tz.is_some(),
            Target::Time(t) => t.tz.is_some(),
        }
    }
    fn utcoffset(&self) -> PyResult<Option<TimeDelta>> {
        match self {
            Target::DateTime(d) => d.utcoffset(),
            Target::Time(t) => t.utcoffset(),
        }
    }
    fn tzname(&self) -> Option<String> {
        match self {
            Target::DateTime(d) => d.tzname(),
            Target::Time(t) => t.tz.as_ref().and_then(|z| z.tzname(None)),
        }
    }
}

/// `Formatter().format(dt, fmt)`.
///
/// # Errors
///
/// `AttributeError` for date tokens of a time, errors of the time zone.
pub fn format(target: Target<'_>, fmt: &str) -> PyResult<String> {
    let mut out = String::new();
    let mut last = 0;
    for caps in pyre::constant(&FORMAT_RE)?.captures_iter(fmt) {
        let Some(whole) = caps.get(0) else { continue };
        out.push_str(&fmt[last..whole.start()]);
        last = whole.end();
        let g1 = caps.get(1).map(|m| m.as_str()).filter(|s| !s.is_empty());
        let g2 = caps.get(2).map(|m| m.as_str()).filter(|s| !s.is_empty());
        if let Some(g) = g1.or(g2) {
            out.push_str(g);
        } else if let Some(token) = caps.get(3) {
            out.push_str(&format_token(target, token.as_str())?);
        } else {
            // `_format_token(dt, None)` returns None: `re.sub` rejects it.
            return Err(PyError::type_error("expected str instance, NoneType found"));
        }
    }
    out.push_str(&fmt[last..]);
    Ok(out)
}

fn format_token(t: Target<'_>, token: &str) -> PyResult<String> {
    let date_format = match token {
        "LTS" => Some("h:mm:ss A"),
        "LT" => Some("h:mm A"),
        "L" => Some("MM/DD/YYYY"),
        "LL" => Some("MMMM D, YYYY"),
        "LLL" => Some("MMMM D, YYYY h:mm A"),
        "LLLL" => Some("dddd, MMMM D, YYYY h:mm A"),
        _ => None,
    };
    if let Some(f) = date_format {
        return format(t, f);
    }
    // Localizable tokens.
    match token {
        "MMM" => return Ok(MONTHS_ABBREVIATED[t.month()? as usize].to_owned()),
        "MMMM" => return Ok(MONTHS_WIDE[t.month()? as usize].to_owned()),
        "dd" => return Ok(DAYS_SHORT[t.day_of_week()? as usize].to_owned()),
        "ddd" => return Ok(DAYS_ABBREVIATED[t.day_of_week()? as usize].to_owned()),
        "dddd" => return Ok(DAYS_WIDE[t.day_of_week()? as usize].to_owned()),
        "e" => {
            return Ok(crate::pyint::modulo(
                crate::pyint::modulo(t.day_of_week()?, 7) - FIRST_DAY,
                7,
            )
            .to_string());
        }
        "Do" => return Ok(ordinalize(t.day()?)),
        "do" => return Ok(ordinalize(crate::pyint::modulo(t.day_of_week()? + 1, 7))),
        "Mo" => return Ok(ordinalize(t.month()?)),
        "Qo" => return Ok(ordinalize(t.quarter()?)),
        "wo" => {
            let d = t.dt("week_of_year")?;
            return Ok(ordinalize(i64::from(
                calendar::iso_calendar(d.n.year, d.n.month, d.n.day).1,
            )));
        }
        "DDDo" => return Ok(ordinalize(t.day_of_year()?)),
        "eo" => {
            return Ok(ordinalize(
                crate::pyint::modulo(crate::pyint::modulo(t.day_of_week()?, 7) - FIRST_DAY, 7) + 1,
            ));
        }
        "A" => return Ok(if t.hour() >= 12 { "PM" } else { "AM" }.to_owned()),
        "Wo" | "a" => return Ok(token.to_owned()),
        _ => {}
    }
    let h12 = |h: i64| if h % 12 == 0 { 12 } else { h % 12 };
    let rule = match token {
        "YYYY" | "Y" => Some(t.year()?.to_string()),
        "YY" => Some(pystr::slice(&t.year()?.to_string(), Some(2), None)),
        "Q" => Some(t.quarter()?.to_string()),
        "MM" => Some(format!("{:02}", t.month()?)),
        "M" => Some(t.month()?.to_string()),
        "DD" => Some(format!("{:02}", t.day()?)),
        "D" => Some(t.day()?.to_string()),
        "DDDD" => Some(format!("{:03}", t.day_of_year()?)),
        "DDD" => Some(t.day_of_year()?.to_string()),
        "d" => Some(crate::pyint::modulo(t.day_of_week()? + 1, 7).to_string()),
        "E" => Some((t.day_of_week()? + 1).to_string()),
        "HH" => Some(format!("{:02}", t.hour())),
        "H" => Some(t.hour().to_string()),
        "hh" => Some(format!("{:02}", h12(t.hour()))),
        "h" => Some(h12(t.hour()).to_string()),
        "mm" => Some(format!("{:02}", t.minute())),
        "m" => Some(t.minute().to_string()),
        "ss" => Some(format!("{:02}", t.second())),
        "s" => Some(t.second().to_string()),
        "S" => Some(format!("{:01}", t.microsecond() / 100_000)),
        "SS" => Some(format!("{:02}", t.microsecond() / 10_000)),
        "SSS" => Some(format!("{:03}", t.microsecond() / 1000)),
        "SSSS" => Some(format!("{:04}", t.microsecond() / 100)),
        "SSSSS" => Some(format!("{:05}", t.microsecond() / 10)),
        "SSSSSS" => Some(format!("{:06}", t.microsecond())),
        "X" => Some(t.dt("int_timestamp")?.int_timestamp()?.to_string()),
        "x" => {
            let d = t.dt("int_timestamp")?;
            Some((d.int_timestamp()? * 1000 + i64::from(d.n.microsecond) / 1000).to_string())
        }
        "zz" => Some(if t.has_tz() {
            t.tzname().unwrap_or_else(|| "None".to_owned())
        } else {
            String::new()
        }),
        "z" => Some(t.dt("timezone_name")?.timezone_name().unwrap_or_default()),
        _ => None,
    };
    if let Some(r) = rule {
        return Ok(r);
    }
    if token == "ZZ" || token == "Z" {
        if !t.has_tz() {
            return Ok(String::new());
        }
        let separator = if token == "Z" { ":" } else { "" };
        let offset = t.utcoffset()?.unwrap_or(TimeDelta::ZERO);
        let minutes = offset.total_seconds() / 60.0;
        let sign = if minutes >= 0.0 { "+" } else { "-" };
        #[allow(clippy::cast_possible_truncation)]
        let whole = (minutes.trunc() as i64).abs();
        return Ok(format!(
            "{sign}{:02}{separator}{:02}",
            whole / 60,
            whole % 60
        ));
    }
    Ok(token.to_owned())
}

/// `re.escape(fmt)` of Python 3.7+.
fn re_escape(fmt: &str) -> String {
    let mut out = String::new();
    for c in fmt.chars() {
        if "()[]{}?*+-|^$\\.&~# \t\n\r\x0b\x0c".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The tokens of `_TOKENS`' third group in the order the backtracking `re` tries them at one
/// position: alternatives left to right, greedy repetitions longest first.
const TOKEN_CANDIDATES: &[&str] = &[
    "Mo",
    "MMMM",
    "MMM",
    "MM",
    "M",
    "Do",
    "DDDo",
    "DDDD",
    "DDD",
    "DD",
    "D",
    "dddd",
    "ddd",
    "dd",
    "do",
    "d",
    "eo",
    "e",
    "EEEE",
    "EEE",
    "EE",
    "E",
    "wo",
    "w|",
    "ww",
    "w",
    "Wo",
    "W|",
    "WW",
    "W",
    "Qo",
    "Q",
    "YYYY",
    "YY",
    "Y",
    "ggggg",
    "gggg",
    "gg",
    "GGGGG",
    "GGGG",
    "GG",
    "a",
    "A",
    "hh",
    "h",
    "HH",
    "H",
    "kk",
    "k",
    "mm",
    "m",
    "ss",
    "s",
    "SSSSSSSSS",
    "SSSSSSSS",
    "SSSSSSS",
    "SSSSSS",
    "SSSSS",
    "SSSS",
    "SSS",
    "SS",
    "S",
    "x",
    "X",
    "zz",
    "z",
    "ZZ",
    "Z",
    "LTS",
    "LT",
    "LLLL",
    "LLL",
    "LL",
    "L",
];

/// `_FROM_FORMAT_RE` as `re.sub` scans the escaped format: the character ranges of its
/// matches.
///
/// The pattern is `(?<!\\\[)` + `_TOKENS` + `(?!\\\])`, and `|` binds weakest: the
/// look-behind belongs to the first alternative (`\[([^\[]*)\]`), the look-ahead to the
/// token group. `re.escape` writes every `[` as `\[`, which the second alternative (`\\(.)`)
/// takes first, so the first alternative never matches and `[...]` escapes nothing (pendulum
/// reads `[example]` as the tokens `e`, `x`, `a`, `m`). The `regex` crate has no look-around:
/// the scan tries the alternatives at each position in the order of the backtracking engine.
fn from_format_matches(text: &[char]) -> Vec<(usize, usize)> {
    let at = |i: usize| text.get(i).copied();
    let followed_ok = |end: usize| !(at(end) == Some('\\') && at(end + 1) == Some(']'));
    let mut out = Vec::new();
    let mut p = 0;
    while p < text.len() {
        // \\(.) : `.` does not match a newline.
        let mut found = (text[p] == '\\' && at(p + 1).is_some_and(|c| c != '\n')).then_some(p + 2);
        if found.is_none() {
            found = TOKEN_CANDIDATES
                .iter()
                .filter(|t| {
                    let n = t.chars().count();
                    text.len() >= p + n && t.chars().eq(text[p..p + n].iter().copied())
                })
                .map(|t| p + t.chars().count())
                .find(|&end| followed_ok(end));
        }
        match found {
            Some(end) => {
                out.push((p, end));
                p = end;
            }
            None => p += 1,
        }
    }
    out
}

/// The Python text of the candidates `_replace_tokens` joins for `token` (`_REGEX_TOKENS` or
/// `_LOCALIZABLE_TOKENS` of the English locale).
fn token_candidates(token: &str) -> PyResult<String> {
    let none_values = || {
        PyError::new(
            Kind::AttributeError,
            "'NoneType' object has no attribute 'values'",
        )
    };
    let joined = |names: &[&str]| names.join("|");
    let r = match token {
        // _LOCALIZABLE_TOKENS first: a None entry reads `locale.translation(None).values()`.
        "Qo" | "Mo" | "DDDo" | "do" | "e" | "eo" | "Wo" | "wo" => return Err(none_values()),
        "MMMM" => joined(&MONTHS_WIDE[1..]),
        "MMM" => joined(&MONTHS_ABBREVIATED[1..]),
        "Do" => r"\d+st|\d+nd|\d+rd|\d+th".to_owned(),
        "dddd" => joined(&DAYS_WIDE),
        "ddd" => joined(&DAYS_ABBREVIATED),
        "dd" => joined(&DAYS_SHORT),
        "A" => "AM|PM".to_owned(),
        "a" => "am|pm".to_owned(),
        // _REGEX_TOKENS.
        "Y" | "x" => r"[+-]?\d+".to_owned(),
        "YY" | "MM" | "HH" | "hh" | "mm" | "ss" => r"\d\d?|\d\d".to_owned(),
        "YYYY" => r"\d{1,4}|\d{4}".to_owned(),
        "Q" | "d" | "E" => r"\d".to_owned(),
        "M" | "D" | "H" | "h" | "m" | "s" => r"\d\d?".to_owned(),
        "DD" => r"[0-9 ]\d?|\d\d".to_owned(),
        "DDD" => r"\d{1,3}".to_owned(),
        "DDDD" => r"\d{3}".to_owned(),
        "S" => r"\d{1,3}|\d".to_owned(),
        "SS" => r"\d{1,3}|\d\d".to_owned(),
        "SSS" => r"\d{1,3}|\d{3}".to_owned(),
        "SSSS" | "SSSSS" | "SSSSSS" => r"\d+".to_owned(),
        "X" => r"[+-]?\d+(\.\d{1,6})?".to_owned(),
        "ZZ" => r"[Zz]|[+-]\d\d(?::?\d\d)?".to_owned(),
        "Z" => r"[Zz]|[+-]\d\d:?\d\d".to_owned(),
        "z" => "[A-Za-z0-9-+]+(/[A-Za-z0-9-+_]+)?".to_owned(),
        _ => return Err(PyError::value(format!("Unsupported token: {token}"))),
    };
    Ok(r)
}

/// Unnamed capturing groups of the candidates of `token`.
fn unnamed_groups(token: &str) -> usize {
    usize::from(token == "X" || token == "z")
}

/// A piece of the pattern `Formatter.parse` builds.
enum Piece {
    /// Text of the escaped format: escaped characters (`\\c`) and plain ones. The scan
    /// keeps or drops whole escapes, so every `\\` here starts one.
    Raw(String),
    /// `(?P<token>candidates)`.
    Group(String, String),
}

/// `re.PatternError` with its position suffix (`re.error.__init__`).
///
/// `pattern` is the pattern up to the error; `multi_line` says whether the whole pattern
/// holds a newline, which is what adds the line and column.
fn pattern_error(msg: &str, pattern: &[char], pos: usize, multi_line: bool) -> PyError {
    let mut text = format!("{msg} at position {pos}");
    if multi_line {
        let line = pattern[..pos].iter().filter(|c| **c == '\n').count() + 1;
        let col = pos
            - pattern[..pos]
                .iter()
                .rposition(|c| *c == '\n')
                .map_or(0, |i| i + 1)
            + 1;
        text = format!("{text} (line {line}, column {col})");
    }
    PyError::new(Kind::PatternError, text)
}

/// The compiled pattern of `Formatter.parse` and the token of each named group.
struct FromFormatPattern {
    full: Regex,
    search: Regex,
    tokens: Vec<String>,
}

/// `Formatter.parse` up to the compilation of its pattern: the `_FROM_FORMAT_RE.sub` with
/// `_replace_tokens`, then `re.compile` (duplicate group names).
fn from_format_pattern(fmt: &str) -> PyResult<FromFormatPattern> {
    let escaped: Vec<char> = re_escape(fmt).chars().collect();
    let matches = from_format_matches(&escaped);
    if matches.is_empty() {
        return Err(PyError::value(
            "The given time string does not match the given format",
        ));
    }
    let mut pieces = Vec::new();
    let mut last = 0;
    for &(start, end) in &matches {
        pieces.push(Piece::Raw(escaped[last..start].iter().collect()));
        last = end;
        let token: String = escaped[start..end].iter().collect();
        if token.starts_with('\\') {
            if token != "\\[" && token != "\\]" {
                pieces.push(Piece::Raw(token));
            }
        } else {
            let candidates = token_candidates(&token)?;
            pieces.push(Piece::Group(token, candidates));
        }
    }
    pieces.push(Piece::Raw(escaped[last..].iter().collect()));

    // The Python pattern (for group numbers and positions) and its translation.
    let mut python: Vec<char> = Vec::new();
    let mut rust = String::new();
    let mut tokens: Vec<String> = Vec::new();
    let mut groups = 0;
    let mut pending_escape = false;
    for piece in &pieces {
        match piece {
            Piece::Raw(text) => {
                for c in text.chars() {
                    python.push(c);
                    if pending_escape || c != '\\' {
                        rust.push_str(&regex::escape(&c.to_string()));
                        pending_escape = false;
                    } else {
                        pending_escape = true;
                    }
                }
            }
            Piece::Group(token, candidates) => {
                groups += 1;
                python.extend("(?P<".chars());
                let name_pos = python.len();
                if let Some(first) = tokens.iter().position(|t| t == token) {
                    let first_group = tokens[..first]
                        .iter()
                        .map(|t| 1 + unnamed_groups(t))
                        .sum::<usize>()
                        + 1;
                    python.extend(token.chars());
                    return Err(pattern_error(
                        &format!(
                            "redefinition of group name {} as group {groups}; was group {first_group}",
                            pystr::repr(token)
                        ),
                        &python,
                        name_pos,
                        // The group candidates hold no newline: the whole pattern holds
                        // one exactly when the escaped format does.
                        escaped.contains(&'\n'),
                    ));
                }
                python.extend(format!("{token}>{candidates})").chars());
                groups += unnamed_groups(token);
                rust.push_str(&format!(
                    "(?P<{token}>{})",
                    pyre::translate(candidates, false, false)?
                ));
                tokens.push(token.clone());
            }
        }
    }
    let build = |p: &str| {
        regex::RegexBuilder::new(p)
            .size_limit(1 << 30)
            .dfa_size_limit(1 << 30)
            .build()
            .map_err(|e| PyError::new(Kind::MemoryError, e.to_string()))
    };
    Ok(FromFormatPattern {
        full: build(&format!(r"\A(?:{rust})\z"))?,
        search: build(&rust)?,
        tokens,
    })
}

/// The elements `Formatter.parse` collects.
#[derive(Default)]
struct Parsed {
    year: Option<BigInt>,
    month: Option<BigInt>,
    day: Option<BigInt>,
    hour: Option<BigInt>,
    minute: Option<BigInt>,
    second: Option<BigInt>,
    microsecond: Option<BigInt>,
    tz: Option<crate::tz::Tz>,
    quarter: Option<BigInt>,
    day_of_week: Option<BigInt>,
    day_of_year: Option<BigInt>,
    pm: Option<bool>,
    timestamp: Option<f64>,
}

/// `Formatter._get_parsed_value` and `_get_parsed_locale_value` for one group.
fn parse_value(token: &str, value: &str, parsed: &mut Parsed) -> PyResult<()> {
    let int = pystr::int;
    let index = |names: &[&str], value: &str| {
        names
            .iter()
            .position(|n| *n == value)
            .map(|i| BigInt::from(i as i64))
    };
    match token {
        "MMMM" => parsed.month = index(&MONTHS_WIDE, value),
        "MMM" => parsed.month = index(&MONTHS_ABBREVIATED, value),
        "Do" => {
            let digits: String = value
                .chars()
                .take_while(|c| pystr::decimal_value(*c).is_some())
                .collect();
            parsed.day = Some(int(&digits)?);
        }
        "dddd" => parsed.day_of_week = index(&DAYS_WIDE, value),
        "ddd" => parsed.day_of_week = index(&DAYS_ABBREVIATED, value),
        "dd" => parsed.day_of_week = index(&DAYS_SHORT, value),
        "A" | "a" => parsed.pm = Some(value.eq_ignore_ascii_case("pm")),
        // `_PARSE_TOKENS` has no `Y`.
        "Y" => return Err(PyError::new(Kind::KeyError, "'Y'")),
        "YYYY" => parsed.year = Some(int(value)?),
        "YY" => {
            let y = int(value)?;
            let base = if y <= BigInt::from(68) { 2000 } else { 1900 };
            parsed.year = Some(y.add(&BigInt::from(base)));
        }
        "Q" => parsed.quarter = Some(int(value)?),
        "MM" | "M" => parsed.month = Some(int(value)?),
        "DDDD" | "DDD" => parsed.day_of_year = Some(int(value)?),
        "DD" | "D" => parsed.day = Some(int(value)?),
        "HH" | "H" => parsed.hour = Some(int(value)?),
        "hh" | "h" => {
            let h = int(value)?;
            if h > BigInt::from(12) {
                return Err(PyError::value("Invalid date"));
            }
            parsed.hour = Some(h);
        }
        "mm" | "m" => parsed.minute = Some(int(value)?),
        "ss" | "s" => parsed.second = Some(int(value)?),
        "S" | "SS" | "SSS" | "SSSS" | "SSSSS" | "SSSSSS" => {
            let factor = 10_i64.pow(6 - token.len() as u32);
            parsed.microsecond = Some(int(value)?.mul_i64(factor));
        }
        "d" => parsed.day_of_week = Some(int(value)?),
        "E" => parsed.day_of_week = Some(int(value)?.sub(&BigInt::from(1))),
        "X" => parsed.timestamp = Some(pystr::float(value)?),
        "x" => parsed.timestamp = Some(pystr::float(value)? / 1e3),
        "ZZ" | "Z" => {
            let negative = value.starts_with('-');
            let rest: String = value.chars().skip(1).collect();
            let (hours, minutes) = match rest.split_once(':') {
                Some((h, m)) => (h.to_owned(), m.to_owned()),
                None => {
                    let rest = if rest.chars().count() == 2 {
                        format!("{rest}00")
                    } else {
                        rest
                    };
                    (
                        pystr::slice(&rest, Some(0), Some(2)),
                        pystr::slice(&rest, Some(2), Some(4)),
                    )
                }
            };
            let mut offset = int(&hours)?.mul_i64(60).add(&int(&minutes)?).mul_i64(60);
            if negative {
                offset = offset.neg();
            }
            parsed.tz = Some(tz::fixed_timezone(&offset)?);
        }
        "z" => {
            if !crate::tzdb::available_timezones()
                .iter()
                .any(|k| k == value)
            {
                return Err(PyError::value("Invalid date"));
            }
            parsed.tz = Some(tz::timezone(value)?);
        }
        _ => {}
    }
    Ok(())
}

/// `pendulum.helpers.local_time(unix_time, 0, microsecond)` of the compiled extension
/// (`rust/src/helpers.rs` of pendulum 3.3.0, built with `overflow-checks = false`: its
/// arithmetic wraps, and `as` casts saturate or reinterpret).
fn local_time(unix_time: f64, microsecond: u64) -> [u64; 7] {
    const SECS_PER_DAY: i64 = 86_400;
    const SECS_PER_400_YEARS: i64 = 146_097 * SECS_PER_DAY;
    const SECS_PER_100_YEARS: [i64; 2] = [
        (76 * 365 + 24 * 366) * SECS_PER_DAY,
        (75 * 365 + 25 * 366) * SECS_PER_DAY,
    ];
    const SECS_PER_4_YEARS: [i64; 2] = [4 * 365 * SECS_PER_DAY, (3 * 365 + 366) * SECS_PER_DAY];
    const SECS_PER_YEAR: [i64; 2] = [365 * SECS_PER_DAY, 366 * SECS_PER_DAY];
    const MONTHS_OFFSETS: [[i64; 14]; 2] = [
        [
            -1, 0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334, 365,
        ],
        [
            -1, 0, 31, 60, 91, 121, 152, 182, 213, 244, 274, 305, 335, 366,
        ],
    ];
    let mut year: u64 = 1970;
    let mut seconds = unix_time.floor() as i64;
    if seconds >= 0 {
        seconds = seconds.wrapping_sub(10957 * SECS_PER_DAY);
        year = year.wrapping_add(30);
    } else {
        seconds = seconds.wrapping_add((146_097 - 10957) * SECS_PER_DAY);
        year = year.wrapping_sub(370);
    }
    year = year.wrapping_add(400_u64.wrapping_mul((seconds / SECS_PER_400_YEARS) as u64));
    seconds %= SECS_PER_400_YEARS;
    if seconds < 0 {
        seconds += SECS_PER_400_YEARS;
        year = year.wrapping_sub(400);
    }
    let mut leap = 1;
    while seconds >= SECS_PER_100_YEARS[leap] {
        seconds -= SECS_PER_100_YEARS[leap];
        year = year.wrapping_add(100);
        leap = 0;
    }
    while seconds >= SECS_PER_4_YEARS[leap] {
        seconds -= SECS_PER_4_YEARS[leap];
        year = year.wrapping_add(4);
        leap = 1;
    }
    while seconds >= SECS_PER_YEAR[leap] {
        seconds -= SECS_PER_YEAR[leap];
        year = year.wrapping_add(1);
        leap = 0;
    }
    let mut month = 12;
    let mut day = seconds / SECS_PER_DAY + 1;
    seconds %= SECS_PER_DAY;
    while month != 1 {
        let offset = MONTHS_OFFSETS[leap][month];
        if day > offset {
            day -= offset;
            break;
        }
        month -= 1;
    }
    [
        year,
        month as u64,
        day as u64,
        (seconds / 3600) as u64,
        (seconds % 3600 / 60) as u64,
        (seconds % 60) as u64,
        microsecond,
    ]
}

/// `pendulum.datetime(...)` of `Formatter.parse`'s elements: the C constructor converts each
/// argument to `int` in order before it checks a range.
fn create(values: [&BigInt; 7], tz: Option<&crate::tz::Tz>) -> PyResult<DateTime> {
    let mut v = [0_i64; 7];
    for (slot, value) in v.iter_mut().zip(values) {
        *slot = i64::from(crate::pyint::arg_int(value)?);
    }
    let tz = TzArg::Tz(tz.cloned().unwrap_or_else(tz::utc));
    DateTime::create(
        v[0],
        v[1],
        v[2],
        v[3],
        v[4],
        v[5],
        v[6],
        Some(&tz),
        1,
        false,
        DtClass::Pendulum,
    )
}

/// `pendulum.datetime(year, month, day)` (midnight UTC).
fn utc_date(year: &BigInt, month: &BigInt, day: &BigInt) -> PyResult<DateTime> {
    let zero = BigInt::zero();
    create([year, month, day, &zero, &zero, &zero, &zero], None)
}

/// `pendulum.from_format(string, fmt)` (tz UTC, English locale):
/// `Formatter.parse` and `_check_parsed`.
///
/// # Errors
///
/// The exceptions of pendulum.
pub fn from_format(string: &str, fmt: &str) -> PyResult<DateTime> {
    // `now(tz=tz)` is an argument of `Formatter.parse`: read before anything is checked.
    let now = DateTime::now(&TzArg::Tz(tz::utc()))?;
    let pattern = from_format_pattern(fmt)?;
    if !pattern.full.is_match(string) {
        return Err(PyError::value(format!(
            "String does not match format {fmt}"
        )));
    }
    let mut parsed = Parsed::default();
    for caps in pattern.search.captures_iter(string) {
        for token in &pattern.tokens {
            let Some(value) = caps.name(token).map(|m| m.as_str()) else {
                return Err(PyError::type_error(
                    "int() argument must be a string, a bytes-like object or a real number, not 'NoneType'",
                ));
            };
            parse_value(token, value, &mut parsed)?;
        }
    }
    check_parsed(parsed, &now)
}

/// `Formatter._check_parsed`, then `pendulum.datetime(**parts)` of `from_format`.
fn check_parsed(parsed: Parsed, now: &DateTime) -> PyResult<DateTime> {
    let big = |v: i64| BigInt::from(v);
    let zero = BigInt::zero();
    if let Some(ts) = parsed.timestamp {
        let text = pystr::float_repr(ts);
        let microseconds = match text.split('.').nth(1) {
            Some(frac) => {
                let padded = format!("{frac:0<6}");
                pystr::int(&padded)?
            }
            None => zero.clone(),
        };
        let us = u64::try_from(microseconds.to_i128().unwrap_or(-1))
            .map_err(|_| PyError::overflow("Python int too large to convert to C long"))?;
        let t = local_time(ts, us).map(|x| BigInt::from_i128(i128::from(x)));
        return create([&t[0], &t[1], &t[2], &t[3], &t[4], &t[5], &t[6]], None);
    }
    let mut year = parsed.year.clone();
    let mut month = parsed.month.clone();
    let mut day = parsed.day.clone();
    let mut hour = parsed.hour.clone();
    if let Some(quarter) = &parsed.quarter {
        let mut dt = match &year {
            Some(y) => utc_date(y, &big(1), &big(1))?,
            None => now.clone(),
        };
        dt = dt.start_of("year")?;
        let three_months = Units {
            months: 3,
            ..Units::default()
        };
        while big(i64::from((dt.n.month - 1) / 3 + 1)) != *quarter {
            dt = dt.add(&three_months)?;
        }
        year = Some(big(dt.n.year));
        month = Some(big(i64::from(dt.n.month)));
        day = Some(big(i64::from(dt.n.day)));
    }
    let mut year = year.unwrap_or_else(|| big(now.n.year));
    if let Some(doy) = &parsed.day_of_year {
        let text = format!("{year}-{:0>3}", doy.to_string());
        let dt = match crate::parsing::parse(&text, &crate::parsing::Options::default())? {
            crate::parsing::Value::DateTime(dt) => dt,
            other => return Err(other.no_attribute("month")),
        };
        month = Some(big(i64::from(dt.n.month)));
        day = Some(big(i64::from(dt.n.day)));
    }
    if let Some(dow) = &parsed.day_of_week {
        let or_now = |v: &Option<BigInt>, now_v: u32| match v {
            Some(v) if !v.is_zero() => v.clone(),
            _ => big(i64::from(now_v)),
        };
        let dt = utc_date(
            &year,
            &or_now(&month, now.n.month),
            &or_now(&day, now.n.day),
        )?;
        let dt = dt.start_of("week")?.subtract(&Units {
            days: crate::timedelta::Num::Int(1),
            ..Units::default()
        })?;
        let dow = dow
            .to_i64()
            .ok_or_else(|| PyError::value("Invalid day of week"))?;
        let dt = dt.next(Some(dow), false)?;
        year = big(dt.n.year);
        month = Some(big(i64::from(dt.n.month)));
        day = Some(big(i64::from(dt.n.day)));
    }
    if let Some(pm) = parsed.pm {
        let Some(h) = &hour else {
            return Err(PyError::value("Invalid Date"));
        };
        // (hour, minute, second, microsecond) >= (13, 0, 0, 0)
        let thirteen = big(13);
        let after = if *h != thirteen {
            *h > thirteen
        } else {
            let mut result = true;
            for part in [&parsed.minute, &parsed.second, &parsed.microsecond] {
                match part {
                    None => {
                        return Err(PyError::type_error(
                            "'>=' not supported between instances of 'NoneType' and 'int'",
                        ));
                    }
                    Some(v) if !v.is_zero() => {
                        result = !v.is_negative();
                        break;
                    }
                    Some(_) => {}
                }
            }
            result
        };
        if after {
            return Err(PyError::value("Invalid date"));
        }
        let (_, rem) = h.divmod_i64(12);
        hour = Some(big(rem + if pm { 12 } else { 0 }));
    }
    let given = parsed.year.is_some();
    let month = month.unwrap_or_else(|| big(if given { 1 } else { i64::from(now.n.month) }));
    let day = day.unwrap_or_else(|| {
        big(if given || parsed.month.is_some() {
            1
        } else {
            i64::from(now.n.day)
        })
    });
    let or_zero = |v: &Option<BigInt>| v.clone().unwrap_or_else(BigInt::zero);
    let hour = or_zero(&hour);
    create(
        [
            &year,
            &month,
            &day,
            &hour,
            &or_zero(&parsed.minute),
            &or_zero(&parsed.second),
            &or_zero(&parsed.microsecond),
        ],
        parsed.tz.as_ref(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redefined_token_in_multi_line_pattern() {
        // pendulum.from_format("", fmt) (pendulum 3.3.0, CPython 3.13): re.error names the
        // line and column whenever the whole pattern holds a newline.
        let at = "redefinition of group name 'YYYY' as group 2; was group 1 at position";
        for (fmt, place) in [
            ("YYYY YYYY\n", "29 (line 1, column 30)"),
            ("\nYYYY YYYY", "31 (line 2, column 30)"),
            ("YYYY\nYYYY", "29 (line 2, column 5)"),
        ] {
            let e = from_format("", fmt).unwrap_err();
            assert_eq!(
                (e.kind, e.message),
                (Kind::PatternError, format!("{at} {place}"))
            );
        }
    }
}
