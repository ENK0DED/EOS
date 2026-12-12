//! `date.fromisoformat` and `datetime.fromisoformat` of CPython 3.13
//! (`Modules/_datetimemodule.c`: `parse_isoformat_date`, `parse_hh_mm_ss_ff`,
//! `parse_isoformat_time`, `_find_isoformat_datetime_separator`, `date_fromisoformat`,
//! `datetime_fromisoformat`, `tzinfo_from_isoformat_results`).
//!
//! The C code reads the UTF-8 bytes of the string, with a terminating NUL: reads past
//! the end give 0 here too.

use crate::calendar;
use crate::datetime::{Date, DateClass, DateTime, DtClass, Naive};
use crate::error::{PyError, PyResult};
use crate::pystr;
use crate::timedelta::{Num, TimeDelta};
use crate::tz::{Tz, std_utc};

struct Bytes<'a>(&'a [u8]);

impl Bytes<'_> {
    fn at(&self, i: usize) -> u8 {
        self.0.get(i).copied().unwrap_or(0)
    }
}

fn is_digit(c: u8) -> bool {
    c.is_ascii_digit()
}

/// `parse_digits`: None on a non-digit.
fn parse_digits(b: &Bytes<'_>, p: &mut usize, var: &mut i64, n: usize) -> Option<()> {
    for _ in 0..n {
        let c = b.at(*p);
        *p += 1;
        let d = c.wrapping_sub(b'0');
        if d > 9 {
            return None;
        }
        *var = *var * 10 + i64::from(d);
    }
    Some(())
}

/// `iso_to_ymd`.
fn iso_to_ymd(iso_year: i64, iso_week: i64, iso_day: i64) -> Result<(i64, i64, i64), i32> {
    if !(calendar::MINYEAR..=calendar::MAXYEAR).contains(&iso_year) {
        return Err(-4);
    }
    if iso_week <= 0 || iso_week >= 53 {
        let mut out_of_range = true;
        if iso_week == 53 {
            let first = calendar::weekday(iso_year, 1, 1);
            if first == 3 || (first == 2 && calendar::is_leap(iso_year)) {
                out_of_range = false;
            }
        }
        if out_of_range {
            return Err(-2);
        }
    }
    if iso_day <= 0 || iso_day >= 8 {
        return Err(-3);
    }
    let day_1 = calendar::iso_week1_monday(iso_year);
    let (y, m, d) = calendar::ordinal_to_ymd(day_1 + (iso_week - 1) * 7 + iso_day - 1);
    Ok((y, i64::from(m), i64::from(d)))
}

/// `parse_isoformat_date(dtstr, len)`: (year, month, day) or a negative code.
fn parse_isoformat_date(b: &Bytes<'_>, len: usize) -> Result<(i64, i64, i64), i32> {
    let mut p = 0;
    let (mut year, mut month, mut day) = (0, 0, 0);
    parse_digits(b, &mut p, &mut year, 4).ok_or(-1)?;
    let uses_separator = b.at(p) == b'-';
    if uses_separator {
        p += 1;
    }
    if b.at(p) == b'W' {
        p += 1;
        let (mut iso_week, mut iso_day) = (0, 0);
        parse_digits(b, &mut p, &mut iso_week, 2).ok_or(-3)?;
        if p < len {
            if uses_separator {
                let c = b.at(p);
                p += 1;
                if c != b'-' {
                    return Err(-2);
                }
            }
            parse_digits(b, &mut p, &mut iso_day, 1).ok_or(-4)?;
        } else {
            iso_day = 1;
        }
        return iso_to_ymd(year, iso_week, iso_day).map_err(|rv| -3 + rv);
    }
    parse_digits(b, &mut p, &mut month, 2).ok_or(-1)?;
    if uses_separator {
        let c = b.at(p);
        p += 1;
        if c != b'-' {
            return Err(-2);
        }
    }
    parse_digits(b, &mut p, &mut day, 2).ok_or(-1)?;
    Ok((year, month, day))
}

/// `parse_hh_mm_ss_ff(tstr, tstr_end)`: the fields and the return code (0, 1 or < 0).
fn parse_hh_mm_ss_ff(b: &Bytes<'_>, start: usize, end: usize) -> ([i64; 4], i32) {
    let mut vals = [0i64; 4];
    let mut p = start;
    let mut has_separator = true;
    for i in 0..3 {
        if parse_digits(b, &mut p, &mut vals[i], 2).is_none() {
            return (vals, -3);
        }
        let c = b.at(p);
        p += 1;
        if i == 0 {
            has_separator = c == b':';
        }
        if p >= end {
            return (vals, i32::from(c != 0));
        } else if has_separator && c == b':' {
            continue;
        } else if c == b'.' || c == b',' {
            break;
        } else if !has_separator {
            p -= 1;
        } else {
            return (vals, -4);
        }
    }
    let len_remains = end.saturating_sub(p);
    let to_parse = len_remains.min(6);
    let mut us = 0;
    if parse_digits(b, &mut p, &mut us, to_parse).is_none() {
        return (vals, -3);
    }
    const CORRECTION: [i64; 5] = [100_000, 10_000, 1000, 100, 10];
    if to_parse < 6 {
        // to_parse == 0 reads correction[-1] in C (undefined); a string reaching this
        // with nothing left is rejected by the caller first.
        us *= CORRECTION[to_parse.saturating_sub(1)];
    }
    while is_digit(b.at(p)) {
        p += 1;
    }
    vals[3] = us;
    (vals, i32::from(b.at(p) != 0))
}

/// `parse_isoformat_time`: fields, offset seconds and microseconds, return code.
fn parse_isoformat_time(b: &Bytes<'_>, start: usize, len: usize) -> ([i64; 4], i64, i64, i32) {
    let end = start + len;
    let mut tzpos = start;
    loop {
        let c = b.at(tzpos);
        if c == b'Z' || c == b'+' || c == b'-' {
            break;
        }
        tzpos += 1;
        if tzpos >= end {
            break;
        }
    }
    let (vals, rv) = parse_hh_mm_ss_ff(b, start, tzpos);
    if rv < 0 {
        return (vals, 0, 0, rv);
    } else if tzpos == end {
        return (vals, 0, 0, if rv == 1 { -5 } else { 0 });
    }
    if b.at(tzpos) == b'Z' {
        return (vals, 0, 0, if b.at(tzpos + 1) != 0 { -5 } else { 1 });
    }
    let tzsign = if b.at(tzpos) == b'-' { -1 } else { 1 };
    let (tz, rv) = parse_hh_mm_ss_ff(b, tzpos + 1, end);
    let offset = tzsign * (tz[0] * 3600 + tz[1] * 60 + tz[2]);
    let us = tz[3] * tzsign;
    (vals, offset, us, if rv != 0 { -5 } else { 1 })
}

fn invalid(s: &str) -> PyError {
    PyError::value(format!("Invalid isoformat string: {}", pystr::repr(s)))
}

/// `datetime.date.fromisoformat(s)`.
///
/// # Errors
///
/// `ValueError: Invalid isoformat string: '...'`, or the range errors of `date()`.
pub fn date_fromisoformat(s: &str) -> PyResult<Date> {
    let b = Bytes(s.as_bytes());
    let len = s.len();
    let rv = if len == 7 || len == 8 || len == 10 {
        parse_isoformat_date(&b, len)
    } else {
        Err(-1)
    };
    let (y, m, d) = rv.map_err(|_| invalid(s))?;
    Date::new(y, m, d, DateClass::Stdlib)
}

/// `_find_isoformat_datetime_separator`.
fn find_separator(b: &Bytes<'_>, len: usize) -> Option<usize> {
    if len == 7 {
        return Some(7);
    }
    if b.at(4) == b'-' {
        if b.at(5) == b'W' {
            if len < 8 {
                return None;
            }
            if len > 8 && b.at(8) == b'-' {
                if len == 9 {
                    return None;
                }
                if len > 10 && is_digit(b.at(10)) {
                    return Some(8);
                }
                return Some(10);
            }
            return Some(8);
        }
        return Some(10);
    }
    if b.at(4) == b'W' {
        let mut idx = 7;
        while idx < len {
            if !is_digit(b.at(idx)) {
                break;
            }
            idx += 1;
        }
        if idx < 9 {
            return Some(idx);
        }
        return Some(if idx % 2 == 0 { 7 } else { 8 });
    }
    Some(8)
}

/// `datetime.datetime.fromisoformat(s)` (a stdlib value; its tz a `datetime.timezone`).
///
/// # Errors
///
/// `ValueError: Invalid isoformat string: '...'`, and the range errors of `datetime()` and
/// `timezone()`.
pub fn datetime_fromisoformat(s: &str) -> PyResult<DateTime> {
    if pystr::len(s) < 7 {
        return Err(invalid(s));
    }
    let b = Bytes(s.as_bytes());
    let len = s.len();
    // -1 of the C code (a separator not found) is read as a huge size_t; it then fails.
    let Some(sep) = find_separator(&b, len) else {
        return Err(invalid(s));
    };
    let mut rv = parse_isoformat_date(&b, sep).map(|ymd| (ymd, [0i64; 4], 0i64, 0i64, 0));
    if let Ok((ymd, _, _, _, _)) = rv
        && len > sep
    {
        let lead = b.at(sep);
        let width = if lead & 0x80 == 0 {
            1
        } else {
            match lead & 0xf0 {
                0xe0 => 3,
                0xf0 => 4,
                _ => 2,
            }
        };
        let p = sep + width;
        let rest = len.saturating_sub(p);
        let (vals, off, us, code) = parse_isoformat_time(&b, p, rest);
        rv = if code < 0 {
            Err(code)
        } else {
            Ok((ymd, vals, off, us, code))
        };
    }
    let ((y, m, d), t, off, us, code) = rv.map_err(|_| invalid(s))?;
    let tz = if code == 1 {
        if off == 0 {
            Some(std_utc())
        } else {
            let delta = TimeDelta::new(
                Num::ZERO,
                Num::Int(off),
                Num::Int(us),
                Num::ZERO,
                Num::ZERO,
                Num::ZERO,
                Num::ZERO,
            )?;
            Some(new_timezone(delta)?)
        }
    } else {
        None
    };
    let n = Naive::new(y, m, d, t[0], t[1], t[2], t[3])?;
    Ok(DateTime::new(n, 0, tz, DtClass::Stdlib))
}

/// `new_timezone(offset, NULL)`.
fn new_timezone(delta: TimeDelta) -> PyResult<Tz> {
    if !delta.is_nonzero() {
        return Ok(std_utc());
    }
    let us = delta.total_microseconds();
    if us <= -86_400_000_000 || us >= 86_400_000_000 {
        return Err(PyError::value(format!(
            "offset must be a timedelta strictly between -timedelta(hours=24) and timedelta(hours=24), not {}.",
            delta.repr()
        )));
    }
    Ok(crate::tz::std_timezone(delta, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_cpython() {
        // ISO weekday 7 is Sunday; 0 and 8 are rejected.
        let week = |s| date_fromisoformat(s).map(|d| (d.year, d.month, d.day));
        assert_eq!(week("2024-W01-7"), Ok((2024, 1, 7)));
        assert_eq!(week("2020-W53-7"), Ok((2021, 1, 3)));
        for bad in ["2024-W01-8", "2024-W01-0"] {
            assert_eq!(
                date_fromisoformat(bad).map_err(|e| e.message),
                Err(format!("Invalid isoformat string: '{bad}'"))
            );
        }
        assert!(date_fromisoformat("2024-02-29").is_ok());
        assert!(date_fromisoformat("2024-W09-4").is_ok());
        assert_eq!(
            date_fromisoformat("2024-2-29").map_err(|e| e.message),
            Err("Invalid isoformat string: '2024-2-29'".to_owned())
        );
        let dt = datetime_fromisoformat("2024-10-27T02:30:00+01:00").ok();
        assert_eq!(dt.map(|d| d.n.hour), Some(2));
    }
}
