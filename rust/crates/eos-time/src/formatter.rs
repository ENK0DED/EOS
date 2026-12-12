//! pendulum's `Formatter` (`pendulum/formatting/formatter.py`) in the English locale
//! (`pendulum/locales/en/locale.py`, `pendulum/locales/en/custom.py`): `format` of
//! date-times and times, and the `parse` behind `pendulum.from_format`.
//!
//! `parse` supports the tokens of the formats `datetimeutil.to_datetime` passes; a
//! format with another token raises `NotImplementedError` (not ported). A format with
//! `[` `]` escapes is not ported either: the look-around of `_FROM_FORMAT_RE` is not
//! available in the `regex` crate.

use std::sync::LazyLock;

use regex::Regex;

use crate::calendar;
use crate::datetime::{DateTime, DtClass, Time};
use crate::error::{Kind, PyError, PyResult};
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

static FORMAT_RE: LazyLock<Regex> = LazyLock::new(|| pyre::compile(TOKENS, false, false));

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
    for caps in FORMAT_RE.captures_iter(fmt) {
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

/// Regex of one token for `parse` (`_replace_tokens`), None if not ported.
fn token_regex(token: &str) -> Option<String> {
    let months = |names: &[&str; 13]| names[1..].join("|");
    let r = match token {
        "YYYY" => r"\d{1,4}|\d{4}".to_owned(),
        "YY" => r"\d\d?|\d\d".to_owned(),
        "Y" => r"[+-]?\d+".to_owned(),
        "M" | "D" | "H" | "h" | "m" | "s" => r"\d\d?".to_owned(),
        "MM" | "HH" | "hh" | "mm" | "ss" => r"\d\d?|\d\d".to_owned(),
        "DD" => r"[0-9 ]\d?|\d\d".to_owned(),
        "MMM" => months(&MONTHS_ABBREVIATED),
        "MMMM" => months(&MONTHS_WIDE),
        "z" => r"[A-Za-z0-9\-+]+(/[A-Za-z0-9\-+_]+)?".to_owned(),
        _ => return None,
    };
    Some(format!("(?P<{token}>{r})"))
}

/// `pendulum.from_format(string, fmt)` (tz UTC, English locale).
///
/// # Errors
///
/// `ValueError` as pendulum raises it; `NotImplementedError` for tokens that are not
/// ported.
pub fn from_format(string: &str, fmt: &str) -> PyResult<DateTime> {
    let escaped = re_escape(fmt);
    let mut pattern = String::new();
    let mut last = 0;
    let mut any = false;
    for caps in FORMAT_RE.captures_iter(&escaped) {
        let Some(whole) = caps.get(0) else { continue };
        any = true;
        pattern.push_str(&escaped[last..whole.start()]);
        last = whole.end();
        let token = whole.as_str();
        if token.starts_with('[') {
            return Err(PyError::new(
                Kind::NotImplementedError,
                "from_format with [...] is not ported",
            ));
        } else if let Some(rest) = token.strip_prefix('\\') {
            if rest == "[" || rest == "]" {
                return Err(PyError::new(
                    Kind::NotImplementedError,
                    "from_format with [...] is not ported",
                ));
            }
            pattern.push_str(token);
        } else {
            match token_regex(token) {
                Some(r) => pattern.push_str(&r),
                None => {
                    return Err(PyError::new(
                        Kind::NotImplementedError,
                        format!("from_format token {token} is not ported"),
                    ));
                }
            }
        }
    }
    pattern.push_str(&escaped[last..]);
    if !any {
        return Err(PyError::value(
            "The given time string does not match the given format",
        ));
    }
    let full = pyre::full(&pattern, false, false);
    if !full.is_match(string) {
        return Err(PyError::value(format!(
            "String does not match format {fmt}"
        )));
    }
    let re = pyre::compile(&pattern, false, false);
    let mut year = None;
    let mut month = None;
    let mut day = None;
    let mut hour = None;
    let mut minute = None;
    let mut second = None;
    let mut tz = None;
    let int = |s: &str| -> PyResult<i64> {
        let v = pystr::int(s)?;
        i64::try_from(v).map_err(|_| PyError::overflow("Python int too large to convert to C long"))
    };
    for caps in re.captures_iter(string) {
        for name in re.capture_names().flatten() {
            let Some(value) = caps.name(name).map(|m| m.as_str()) else {
                return Err(PyError::type_error(
                    "int() argument must be a string, a bytes-like object or a real number, not 'NoneType'",
                ));
            };
            match name {
                "YYYY" => year = Some(int(value)?),
                "YY" => {
                    let y = int(value)?;
                    year = Some(if y <= 68 { y + 2000 } else { y + 1900 });
                }
                "MM" | "M" => month = Some(int(value)?),
                "MMM" => {
                    month = MONTHS_ABBREVIATED
                        .iter()
                        .position(|m| *m == value)
                        .map(|i| i as i64)
                }
                "MMMM" => {
                    month = MONTHS_WIDE
                        .iter()
                        .position(|m| *m == value)
                        .map(|i| i as i64)
                }
                "DD" | "D" => day = Some(int(value)?),
                "HH" | "H" => hour = Some(int(value)?),
                "mm" | "m" => minute = Some(int(value)?),
                "ss" | "s" => second = Some(int(value)?),
                "z" => {
                    if !crate::tzdb::available_timezones()
                        .iter()
                        .any(|k| k == value)
                    {
                        return Err(PyError::value("Invalid date"));
                    }
                    tz = Some(tz::timezone(value)?);
                }
                _ => {}
            }
        }
    }
    // _check_parsed: no timestamp, quarter, day of year or week, meridiem.
    let now = DateTime::now(&TzArg::Tz(tz::utc()))?;
    let year_given = year.is_some();
    let year = year.unwrap_or(now.n.year);
    let month_given = month.is_some();
    let month = match month {
        Some(m) => m,
        None if year_given => 1,
        None => i64::from(now.n.month),
    };
    let day = match day {
        Some(d) => d,
        None if year_given || month_given => 1,
        None => i64::from(now.n.day),
    };
    let tz = tz.unwrap_or_else(tz::utc);
    DateTime::create(
        year,
        month,
        day,
        hour.unwrap_or(0),
        minute.unwrap_or(0),
        second.unwrap_or(0),
        0,
        Some(&TzArg::Tz(tz)),
        1,
        false,
        DtClass::Pendulum,
    )
}
