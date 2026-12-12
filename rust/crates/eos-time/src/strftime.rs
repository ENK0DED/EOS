//! `strftime` of `datetime`, `date` and `time`: CPython 3.13's `wrap_strftime`
//! (`Modules/_datetimemodule.c`) and `time.strftime` (`Modules/timemodule.c`) on glibc
//! 2.43's `wcsftime` (`time/strftime_l.c`, built wide) in the C locale.
//!
//! `wrap_strftime` replaces `%z`, `%:z`, `%Z` and `%f` itself. `time.strftime` hands each run
//! of ASCII characters other than NUL to `wcsftime` and copies the other characters up to the
//! next `%`; its buffer starts at 1024 characters and doubles up to 256 times the length of
//! the run, and a result that does not fit (or is empty) becomes the empty string.
//!
//! Two directives read state of the C library that the port does not hold, and raise
//! `NotImplementedError`: `%s` (glibc's `mktime` in the process zone) and a `%Z` with a flag,
//! width or modifier on an aware value (the `tzname` that glibc's last `localtime` call left).

use crate::error::{Kind, PyError, PyResult};
use crate::timedelta::TimeDelta;

/// The fields of the `struct tm` that `time.strftime` builds (`gettmarg`).
#[derive(Clone, Copy, Debug)]
pub struct Tm {
    /// Year (`tm_year + 1900`).
    pub year: i64,
    /// Month, 1 to 12.
    pub month: u32,
    /// Day of the month.
    pub day: u32,
    /// Hour.
    pub hour: u32,
    /// Minute.
    pub minute: u32,
    /// Second.
    pub second: u32,
    /// Python's weekday: Monday is 0.
    pub weekday: u32,
    /// Day of the year, 1 to 366.
    pub yday: u32,
    /// `tm_isdst`: -1 unknown, 0 or 1.
    pub isdst: i32,
}

/// What `wrap_strftime` reads from the object.
pub struct Source<'a> {
    /// The `struct tm` of `timetuple()`.
    pub tm: Tm,
    /// Microseconds (`%f`).
    pub microsecond: u32,
    /// `utcoffset()`, None without a tzinfo or when it returns None.
    pub utcoffset: &'a dyn Fn() -> PyResult<Option<TimeDelta>>,
    /// `tzname()`, None without a tzinfo or when it returns None.
    pub tzname: &'a dyn Fn() -> PyResult<Option<String>>,
}

/// `format_utcoffset`.
fn format_utcoffset(offset: Option<TimeDelta>, sep: &str) -> PyResult<String> {
    let Some(offset) = offset else {
        return Ok(String::new());
    };
    let (sign, offset) = if offset.days() < 0 {
        ('-', offset.neg()?)
    } else {
        ('+', offset)
    };
    let us = offset.microseconds();
    let seconds = offset.seconds();
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    Ok(if us != 0 {
        format!("{sign}{hours:02}{sep}{minutes:02}{sep}{seconds:02}.{us:06}")
    } else if seconds != 0 {
        format!("{sign}{hours:02}{sep}{minutes:02}{sep}{seconds:02}")
    } else {
        format!("{sign}{hours:02}{sep}{minutes:02}")
    })
}

/// `wrap_strftime(object, format, timetuple, tzinfoarg)`, then `time.strftime`.
///
/// # Errors
///
/// The errors of `utcoffset()` and `tzname()` when the format uses them, and
/// `NotImplementedError` as described in the module.
pub fn wrap_strftime(format: &str, source: &Source<'_>) -> PyResult<String> {
    let chars: Vec<char> = format.chars().collect();
    let mut out = String::new();
    let (mut z, mut colon_z, mut big_z, mut f): (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    ) = (None, None, None, None);
    let mut start = 0;
    let mut i = 0;
    let mut replaced = false;
    while i < chars.len() {
        let Some(pos) = chars[i..].iter().position(|c| *c == '%') else {
            break;
        };
        let end = i + pos;
        i = end + 1;
        if i == chars.len() {
            break;
        }
        let ch = chars[i];
        i += 1;
        let replacement = if ch == 'z' {
            if z.is_none() {
                z = Some(format_utcoffset((source.utcoffset)()?, "")?);
            }
            z.clone()
        } else if ch == ':' && chars.get(i) == Some(&'z') {
            i += 1;
            if colon_z.is_none() {
                colon_z = Some(format_utcoffset((source.utcoffset)()?, ":")?);
            }
            colon_z.clone()
        } else if ch == 'Z' {
            if big_z.is_none() {
                big_z = Some((source.tzname)()?.unwrap_or_default().replace('%', "%%"));
            }
            big_z.clone()
        } else if ch == 'f' {
            if f.is_none() {
                f = Some(format!("{:06}", source.microsecond));
            }
            f.clone()
        } else {
            None
        };
        if let Some(r) = replacement {
            out.extend(&chars[start..end]);
            out.push_str(&r);
            start = i;
            replaced = true;
        }
    }
    let new_format = if replaced {
        out.extend(&chars[start..]);
        out
    } else {
        format.to_owned()
    };
    time_strftime(&new_format, &source.tm)
}

/// `time.strftime(format, tm)`.
fn time_strftime(format: &str, tm: &Tm) -> PyResult<String> {
    let c = CTm::of(tm);
    let chars: Vec<char> = format.chars().collect();
    let mut out = String::new();
    let mut bufsize: usize = 1024;
    let mut i = 0;
    while i < chars.len() {
        let mut chunk = Vec::new();
        while i < chars.len() && chars[i] != '\0' && (chars[i] as u32) < 128 {
            chunk.push(chars[i] as u8);
            i += 1;
        }
        if !chunk.is_empty() {
            // time_strftime1: retry with a doubled buffer while the result is empty and the
            // buffer is below 256 times the run.
            let mut cap = bufsize;
            while cap < 256 * chunk.len() {
                cap += cap;
            }
            match strftime_internal(&chunk, &c, cap)? {
                // glibc succeeds when the result and its NUL fit.
                Some(bytes) if !bytes.is_empty() => {
                    while bytes.len() >= bufsize {
                        bufsize += bufsize;
                    }
                    out.push_str(&String::from_utf8_lossy(&bytes));
                }
                _ => bufsize = cap,
            }
        }
        while i < chars.len() && chars[i] != '%' {
            out.push(chars[i]);
            i += 1;
        }
    }
    Ok(out)
}

/// The `struct tm` of glibc: Sunday is weekday 0, the day of the year counts from 0.
#[derive(Clone, Copy)]
struct CTm {
    year: i64,
    mon: i64,
    mday: i64,
    hour: i64,
    min: i64,
    sec: i64,
    wday: i64,
    yday: i64,
    isdst: i32,
}

impl CTm {
    fn of(tm: &Tm) -> Self {
        Self {
            year: tm.year,
            mon: i64::from(tm.month) - 1,
            mday: i64::from(tm.day),
            hour: i64::from(tm.hour),
            min: i64::from(tm.minute),
            sec: i64::from(tm.second),
            wday: (i64::from(tm.weekday) + 1) % 7,
            yday: i64::from(tm.yday) - 1,
            // time_strftime clamps tm_isdst to -1..1.
            isdst: tm.isdst.clamp(-1, 1),
        }
    }
}

const WEEKDAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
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

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// `iso_week_days`: the days since the start of the ISO week-based year of `yday`.
fn iso_week_days(yday: i64, wday: i64) -> i64 {
    let big_enough_multiple_of_7 = (366 / 7 + 2) * 7;
    yday - (yday - wday + 4 + big_enough_multiple_of_7) % 7 + 4 - 1
}

/// The output of one `__strftime_internal` call: `None` when it would not fit in `maxsize`
/// (glibc returns 0).
struct Writer {
    out: Vec<u8>,
    maxsize: usize,
}

impl Writer {
    /// glibc's `add`: pad to `width` (zeros for the `0` flag, else spaces), then the bytes.
    fn add(&mut self, bytes: &[u8], width: i64, pad: u8) -> bool {
        let n = bytes.len() as i64;
        let delta = width - n;
        let incr = n + delta.max(0);
        if incr as u128 >= (self.maxsize - self.out.len()) as u128 {
            return false;
        }
        if delta > 0 {
            let fill = if pad == b'0' { b'0' } else { b' ' };
            self.out.extend(std::iter::repeat_n(fill, delta as usize));
        }
        self.out.extend_from_slice(bytes);
        true
    }
}

/// `cpy`: `add` with the case conversion.
fn case_converted(text: &[u8], to_lowcase: bool, to_uppcase: bool) -> Vec<u8> {
    if to_lowcase {
        text.to_ascii_lowercase()
    } else if to_uppcase {
        text.to_ascii_uppercase()
    } else {
        text.to_vec()
    }
}

/// `__strftime_internal` of the wide build in the C locale (no eras, no alternative digits).
fn strftime_internal(format: &[u8], tp: &CTm, maxsize: usize) -> PyResult<Option<Vec<u8>>> {
    let mut w = Writer {
        out: Vec::new(),
        maxsize,
    };
    let hour12 = match tp.hour {
        h if h > 12 => h - 12,
        0 => 12,
        h => h,
    };
    let at = |k: usize| format.get(k).copied().unwrap_or(0);
    let mut f = 0;
    while f < format.len() {
        if format[f] != b'%' {
            if !w.add(&format[f..=f], -1, 0) {
                return Ok(None);
            }
            f += 1;
            continue;
        }
        let percent = f;
        let mut pad = 0_u8;
        let mut to_lowcase = false;
        let mut to_uppcase = false;
        let mut change_case = false;
        loop {
            f += 1;
            match at(f) {
                c @ (b'_' | b'-' | b'0') => pad = c,
                b'^' => to_uppcase = true,
                b'#' => change_case = true,
                _ => break,
            }
        }
        let mut width: i64 = -1;
        if at(f).is_ascii_digit() {
            width = 0;
            while at(f).is_ascii_digit() {
                let d = i64::from(at(f) - b'0');
                width = if width > i64::from(i32::MAX) / 10
                    || (width == i64::from(i32::MAX) / 10 && d > i64::from(i32::MAX) % 10)
                {
                    i64::from(i32::MAX)
                } else {
                    width * 10 + d
                };
                f += 1;
            }
        }
        let modifier = match at(f) {
            c @ (b'E' | b'O') => {
                f += 1;
                c
            }
            _ => 0,
        };
        let format_char = at(f);
        // A number: (minimum digits, value, pad with spaces).
        let mut number: Option<(i64, i64, bool)> = None;
        let mut text: Option<Vec<u8>> = None;
        let mut subformat: Option<&[u8]> = None;
        let mut bad = false;
        let year = tp.year;
        match format_char {
            b'%' => {
                if modifier != 0 {
                    bad = true;
                } else {
                    text = Some(b"%".to_vec());
                }
            }
            b'a' | b'A' => {
                if modifier != 0 {
                    bad = true;
                } else {
                    if change_case {
                        to_uppcase = true;
                        to_lowcase = false;
                    }
                    let name = WEEKDAYS[tp.wday as usize];
                    text = Some(
                        if format_char == b'a' {
                            &name[..3]
                        } else {
                            name
                        }
                        .into(),
                    );
                }
            }
            b'b' | b'h' | b'B' => {
                if change_case {
                    to_uppcase = true;
                    to_lowcase = false;
                }
                if modifier == b'E' {
                    bad = true;
                } else {
                    let name = MONTHS[tp.mon as usize];
                    text = Some(
                        if format_char == b'B' {
                            name
                        } else {
                            &name[..3]
                        }
                        .into(),
                    );
                }
            }
            b'c' => {
                if modifier == b'O' {
                    bad = true;
                } else {
                    subformat = Some(b"%a %b %e %H:%M:%S %Y");
                }
            }
            b'C' => number = Some((1, year / 100 - i64::from(year % 100 < 0), false)),
            b'x' => {
                if modifier == b'O' {
                    bad = true;
                } else {
                    subformat = Some(b"%m/%d/%y");
                }
            }
            b'D' => {
                if modifier != 0 {
                    bad = true;
                } else {
                    subformat = Some(b"%m/%d/%y");
                }
            }
            b'd' | b'e' | b'H' | b'I' | b'k' | b'l' | b'j' | b'M' | b'm' | b'S' | b'U' | b'W'
            | b'w' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    number = Some(match format_char {
                        b'd' => (2, tp.mday, false),
                        b'e' => (2, tp.mday, true),
                        b'H' => (2, tp.hour, false),
                        b'I' => (2, hour12, false),
                        b'k' => (2, tp.hour, true),
                        b'l' => (2, hour12, true),
                        b'j' => (3, 1 + tp.yday, false),
                        b'M' => (2, tp.min, false),
                        b'm' => (2, tp.mon + 1, false),
                        b'S' => (2, tp.sec, false),
                        b'U' => (2, (tp.yday - tp.wday + 7) / 7, false),
                        b'W' => (2, (tp.yday - (tp.wday - 1 + 7) % 7 + 7) / 7, false),
                        _ => (1, tp.wday, false),
                    });
                }
            }
            b'F' => {
                if modifier != 0 {
                    bad = true;
                } else {
                    subformat = Some(b"%Y-%m-%d");
                }
            }
            b'n' => text = Some(b"\n".to_vec()),
            b't' => text = Some(b"\t".to_vec()),
            b'P' | b'p' => {
                if format_char == b'P' {
                    to_lowcase = true;
                }
                if change_case {
                    to_uppcase = false;
                    to_lowcase = true;
                }
                text = Some(if tp.hour > 11 { b"PM" } else { b"AM" }.to_vec());
            }
            b'R' => subformat = Some(b"%H:%M"),
            b'r' => subformat = Some(b"%I:%M:%S %p"),
            b's' => {
                return Err(PyError::new(
                    Kind::NotImplementedError,
                    "strftime %s (glibc mktime in the process zone) is not ported",
                ));
            }
            b'X' => {
                if modifier == b'O' {
                    bad = true;
                } else {
                    subformat = Some(b"%H:%M:%S");
                }
            }
            b'T' => subformat = Some(b"%H:%M:%S"),
            b'u' => number = Some((1, (tp.wday - 1 + 7) % 7 + 1, false)),
            b'V' | b'g' | b'G' => {
                if modifier == b'E' {
                    bad = true;
                } else {
                    let mut iso_year = year;
                    let mut days = iso_week_days(tp.yday, tp.wday);
                    if days < 0 {
                        iso_year -= 1;
                        days = iso_week_days(tp.yday + 365 + i64::from(is_leap(iso_year)), tp.wday);
                    } else {
                        let d =
                            iso_week_days(tp.yday - (365 + i64::from(is_leap(iso_year))), tp.wday);
                        if d >= 0 {
                            iso_year += 1;
                            days = d;
                        }
                    }
                    number = Some(match format_char {
                        b'g' => (2, (iso_year % 100 + 100) % 100, false),
                        b'G' => (1, iso_year, false),
                        _ => (2, days / 7 + 1, false),
                    });
                }
            }
            b'Y' => {
                if modifier == b'O' {
                    bad = true;
                } else {
                    number = Some((1, year, false));
                }
            }
            b'y' => number = Some((2, ((year - 1900) % 100 + 100) % 100, false)),
            b'Z' => {
                if tp.isdst >= 0 {
                    return Err(PyError::new(
                        Kind::NotImplementedError,
                        "strftime %Z with a flag, width or modifier on an aware value (glibc tzname) is not ported",
                    ));
                }
                // The wide build: an empty zone padded to the width, no case conversion.
                let fill = if pad == b'0' || pad == b'+' {
                    b'0'
                } else {
                    b' '
                };
                let wide = if pad == b'-' || width < 0 { 0 } else { width };
                if wide as u128 >= (w.maxsize - w.out.len()) as u128 {
                    return Ok(None);
                }
                w.out.extend(std::iter::repeat_n(fill, wide as usize));
                f += 1;
                continue;
            }
            b'z' => {
                if tp.isdst >= 0 {
                    // tm_gmtoff of the struct_time of timetuple() is 0.
                    if !w.add(b"+", width, pad) {
                        return Ok(None);
                    }
                    number = Some((4, 0, false));
                } else {
                    f += 1;
                    continue;
                }
            }
            _ => bad = true,
        }
        if bad {
            // `\0`: a `%` at the end of the run; the directive is copied as it is.
            if format_char == 0 {
                f -= 1;
            }
            // bad_format copies back to the nearest `%`: the format character itself when
            // it is one (`%E%` gives `%`).
            let from = format[percent..=f]
                .iter()
                .rposition(|c| *c == b'%')
                .map_or(percent, |k| percent + k);
            let directive = case_converted(&format[from..=f], to_lowcase, to_uppcase);
            if !w.add(&directive, width, pad) {
                return Ok(None);
            }
        } else if let Some(t) = text {
            if !w.add(&case_converted(&t, to_lowcase, to_uppcase), width, pad) {
                return Ok(None);
            }
        } else if let Some(sub) = subformat {
            let mut inner = strftime_internal(sub, tp, usize::MAX)?.unwrap_or_default();
            if to_uppcase {
                inner = inner.to_ascii_uppercase();
            }
            if !w.add(&inner, width, pad) {
                return Ok(None);
            }
        } else if let Some((d, value, spacepad)) = number {
            if spacepad && pad != b'0' && pad != b'-' {
                pad = b'_';
            }
            let digits = d.max(width);
            let negative = value < 0;
            let mut buf: Vec<u8> = value.unsigned_abs().to_string().into_bytes();
            if negative {
                buf.insert(0, b'-');
            }
            if pad != b'-' {
                let padding = digits - buf.len() as i64;
                if padding > 0 {
                    if pad == b'_' {
                        if padding as u128 >= (w.maxsize - w.out.len()) as u128 {
                            return Ok(None);
                        }
                        w.out.extend(std::iter::repeat_n(b' ', padding as usize));
                        width = if width > padding { width - padding } else { 0 };
                    } else {
                        if digits as u128 >= (w.maxsize - w.out.len()) as u128 {
                            return Ok(None);
                        }
                        if negative {
                            buf.remove(0);
                            w.out.push(b'-');
                        }
                        w.out.extend(std::iter::repeat_n(b'0', padding as usize));
                        width = 0;
                    }
                }
            }
            if !w.add(&case_converted(&buf, to_lowcase, to_uppcase), width, pad) {
                return Ok(None);
            }
        }
        f += 1;
    }
    Ok(Some(w.out))
}
