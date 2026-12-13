//! Strings to timestamps (`convert_str_to_tsobject`): pandas' ISO 8601 parser
//! (`np_datetime_strings.c`) and the `dateutil` fallback (`parsing.pyx`).

use eos_time::datetime::Naive;
use eos_time::dateutil;
use eos_time::error::Kind;
use eos_time::pyint::{self, BigInt};
use eos_time::pystr;
use eos_time::timedelta::TimeDelta;
use eos_time::tz;

use crate::dts::{Dts, is_leapyear};

/// `days_per_month_table[leap][month - 1]`.
fn days_in_month_leap(leap: bool, month: i32) -> i32 {
    crate::dts::days_in_month(if leap { 2000 } else { 2001 }, month)
}
use crate::error::{PdError, PdResult};
use crate::timedelta::is_nat_string;
use crate::timestamp::{
    DtFields, TsObject, astimezone, check_nat_sentinel, check_overflows,
    convert_datetime_to_tsobject, datetime_now, maybe_localize_tso,
};
use crate::unit::{NpyUnit, Reso};
use crate::zone::{
    Ambiguous, DateutilOffset, Localizer, Nonexistent, Zone, tz_localize_to_utc_single,
};

/// What `parse_iso_8601_datetime` returns on success.
#[derive(Clone, Copy, Debug)]
pub(crate) struct IsoParsed {
    /// The fields.
    pub(crate) dts: Dts,
    /// `out_bestunit`.
    pub(crate) bestunit: NpyUnit,
    /// `out_tzoffset` in minutes where `out_local` is 1.
    pub(crate) tzoffset: Option<i32>,
}

/// C `isspace` in the C locale.
fn c_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// `parse_iso_8601_datetime(str, len, want_exc=0, ...)` without a format: `None` where
/// the string is not ISO 8601 as pandas reads it (or a field is out of range).
#[allow(clippy::too_many_lines)]
pub(crate) fn parse_iso_8601(s: &str) -> Option<IsoParsed> {
    let b = s.as_bytes();
    // The C string ends with a NUL: reading past the end gives 0.
    let at = |i: usize| b.get(i).copied().unwrap_or(0);
    let digit = |i: usize| at(i).is_ascii_digit();
    let val = |i: usize| i32::from(at(i)) - i32::from(b'0');
    let mut out = Dts::new(0, 1, 1, 0, 0, 0, 0);
    let mut bestunit;
    let mut tzoffset = None;
    let mut p = 0;
    let len = b.len();
    while p < len && c_space(at(p)) {
        p += 1;
    }
    if at(p) == b'-' {
        p += 1;
    }
    if p >= len {
        return None;
    }
    out.year = 0;
    if at(0) == b'-' {
        let mut numdigits = 0;
        while numdigits < 4 && p < len && digit(p) {
            out.year = 10 * out.year + i64::from(val(p));
            p += 1;
            numdigits += 1;
        }
        if numdigits == 0 {
            return None;
        }
        out.year = -out.year;
    } else if len - p >= 4 && digit(p) && digit(p + 1) && digit(p + 2) && digit(p + 3) {
        out.year = i64::from(1000 * val(p) + 100 * val(p + 1) + 10 * val(p + 2) + val(p + 3));
        p += 4;
    }
    let year_leap = is_leapyear(out.year);
    if p >= len {
        return Some(IsoParsed {
            dts: out,
            bestunit: NpyUnit::Year,
            tzoffset,
        });
    }
    let mut ymd_sep = None;
    if !digit(p) {
        let c = at(p);
        if !matches!(c, b'-' | b'.' | b'/' | b'\\' | b' ') {
            return None;
        }
        ymd_sep = Some(c);
        p += 1;
        if p >= len || !digit(p) {
            return None;
        }
    }
    out.month = val(p);
    p += 1;
    if digit(p) {
        out.month = 10 * out.month + val(p);
        p += 1;
    } else if ymd_sep.is_none() {
        return None;
    }
    if !(1..=12).contains(&out.month) {
        return None;
    }
    if p >= len {
        ymd_sep?;
        return Some(IsoParsed {
            dts: out,
            bestunit: NpyUnit::Month,
            tzoffset,
        });
    }
    if let Some(sep) = ymd_sep {
        if at(p) != sep || len - p == 1 {
            return None;
        }
        p += 1;
    }
    if !digit(p) {
        return None;
    }
    out.day = val(p);
    p += 1;
    if digit(p) {
        out.day = 10 * out.day + val(p);
        p += 1;
    } else if ymd_sep.is_none() {
        return None;
    }
    if out.day < 1 || out.day > days_in_month_leap(year_leap, out.month) {
        return None;
    }
    if p >= len {
        return Some(IsoParsed {
            dts: out,
            bestunit: NpyUnit::Day,
            tzoffset,
        });
    }
    if (at(p) != b'T' && at(p) != b' ') || len - p == 1 {
        return None;
    }
    p += 1;
    if !digit(p) {
        return None;
    }
    out.hour = val(p);
    bestunit = NpyUnit::Hour;
    p += 1;
    let mut hour_was_2_digits = false;
    if digit(p) {
        hour_was_2_digits = true;
        out.hour = 10 * out.hour + val(p);
        p += 1;
        if out.hour >= 24 {
            return None;
        }
    }
    let mut has_hms_sep = false;
    'time: {
        if p >= len {
            if !hour_was_2_digits {
                return None;
            }
            return Some(IsoParsed {
                dts: out,
                bestunit: NpyUnit::Hour,
                tzoffset,
            });
        }
        if at(p) == b':' {
            has_hms_sep = true;
            p += 1;
            if p >= len || !digit(p) {
                return None;
            }
        } else if !digit(p) {
            if !hour_was_2_digits {
                return None;
            }
            break 'time;
        }
        out.min = val(p);
        bestunit = NpyUnit::Minute;
        p += 1;
        if digit(p) {
            out.min = 10 * out.min + val(p);
            p += 1;
            if out.min >= 60 {
                return None;
            }
        } else if !has_hms_sep {
            return None;
        }
        if p >= len {
            return Some(IsoParsed {
                dts: out,
                bestunit: NpyUnit::Minute,
                tzoffset,
            });
        }
        if has_hms_sep && at(p) == b':' {
            p += 1;
            if p >= len || !digit(p) {
                return None;
            }
        } else if !has_hms_sep && digit(p) {
        } else {
            break 'time;
        }
        out.sec = val(p);
        p += 1;
        if digit(p) {
            out.sec = 10 * out.sec + val(p);
            p += 1;
            if out.sec >= 60 {
                return None;
            }
        } else if !has_hms_sep {
            return None;
        }
        if p < len && at(p) == b'.' {
            p += 1;
        } else {
            bestunit = NpyUnit::Second;
            break 'time;
        }
        // Six digits of a sub-second field, zeros for the missing ones.
        let read6 = |field: &mut i32, p: &mut usize| -> usize {
            let mut numdigits = 0;
            for _ in 0..6 {
                *field *= 10;
                if *p < len && digit(*p) {
                    *field += val(*p);
                    *p += 1;
                    numdigits += 1;
                }
            }
            numdigits
        };
        let n = read6(&mut out.us, &mut p);
        if p >= len || !digit(p) {
            bestunit = if n > 3 {
                NpyUnit::Micro
            } else {
                NpyUnit::Milli
            };
            break 'time;
        }
        let n = read6(&mut out.ps, &mut p);
        if p >= len || !digit(p) {
            bestunit = if n > 3 { NpyUnit::Pico } else { NpyUnit::Nano };
            break 'time;
        }
        let n = read6(&mut out.atto, &mut p);
        bestunit = if n > 3 { NpyUnit::Atto } else { NpyUnit::Femto };
    }
    // parse_timezone
    while p < len && c_space(at(p)) {
        p += 1;
    }
    if p >= len {
        return Some(IsoParsed {
            dts: out,
            bestunit,
            tzoffset,
        });
    }
    if at(p) == b'Z' {
        tzoffset = Some(0);
        if len - p == 1 {
            return Some(IsoParsed {
                dts: out,
                bestunit,
                tzoffset,
            });
        }
        p += 1;
    } else if at(p) == b'-' || at(p) == b'+' {
        let neg = at(p) == b'-';
        p += 1;
        let mut minutes = 0;
        let mut hours;
        if len - p >= 2 && digit(p) && digit(p + 1) {
            hours = 10 * val(p) + val(p + 1);
            p += 2;
            if hours >= 24 {
                return None;
            }
        } else if p < len && digit(p) {
            hours = val(p);
            p += 1;
        } else {
            return None;
        }
        if p < len {
            if at(p) == b':' {
                p += 1;
            }
            if len.saturating_sub(p) >= 2 && digit(p) && digit(p + 1) {
                minutes = 10 * val(p) + val(p + 1);
                p += 2;
                if minutes >= 60 {
                    return None;
                }
            } else if p < len && digit(p) {
                minutes = val(p);
                p += 1;
            } else {
                return None;
            }
        }
        if neg {
            hours = -hours;
            minutes = -minutes;
        }
        tzoffset = Some(60 * hours + minutes);
    }
    while p < len && c_space(at(p)) {
        p += 1;
    }
    if p != len {
        return None;
    }
    Some(IsoParsed {
        dts: out,
        bestunit,
        tzoffset,
    })
}

/// `timezone(timedelta(minutes=offset))`: `timezone.utc` for 0.
fn offset_zone(minutes: i32) -> PdResult<Zone> {
    if minutes == 0 {
        return Ok(Zone::utc());
    }
    let td = TimeDelta::from_whole_seconds(i64::from(minutes) * 60)?;
    Ok(Zone::Py(tz::std_timezone(td, None)))
}

/// `get_supported_reso(bestunit)`, at least microseconds.
fn string_reso(bestunit: NpyUnit) -> Reso {
    bestunit.supported().max(Reso::Us)
}

/// `convert_str_to_tsobject(ts, tz, warned_quarter=...)`: a quarter string (`"2024Q1"`)
/// warns unless `warned_quarter` says the array call warned already (`None` always warns).
///
/// # Errors
///
/// The errors of the parsers, of the zone and `OutOfBoundsDatetime`.
pub(crate) fn convert_str_to_tsobject(
    ts: &str,
    tz: Option<&Zone>,
    warned_quarter: Option<&mut bool>,
) -> PdResult<TsObject> {
    if ts.is_empty() || is_nat_string(ts) {
        return Ok(TsObject::nat(tz.cloned()));
    }
    if ts == "now" || ts == "today" {
        let dt = datetime_now(tz)?;
        return convert_datetime_to_tsobject(&dt, tz, 0, Reso::Us);
    }
    if let Some(parsed) = parse_iso_8601(ts) {
        let reso = string_reso(parsed.bestunit);
        let dts = parsed.dts;
        dts.check_bounds(reso)?;
        let ival = dts.to_value(reso)?;
        if let Some(minutes) = parsed.tzoffset {
            let zone = offset_zone(minutes)?;
            let shift = i64::from(minutes) * 60 * reso.per_second();
            let value = ival.checked_sub(shift).ok_or_else(|| {
                PdError::oob_datetime(format!("Out of bounds {} timestamp: {ts}", reso.attrname()))
            })?;
            check_nat_sentinel(value, &dts, reso)?;
            let mut obj = TsObject {
                dts,
                value,
                tz: Some(zone),
                fold: 0,
                reso,
            };
            match tz {
                None => {
                    check_overflows(&obj)?;
                    return Ok(obj);
                }
                Some(target) => {
                    adjust_tsobject_tz_using_offset(&mut obj, target)?;
                    return Ok(obj);
                }
            }
        }
        let mut value = ival;
        if let Some(zone) = tz {
            value = tz_localize_to_utc_single(
                ival,
                Some(zone),
                &Ambiguous::Raise,
                &Nonexistent::Raise,
                reso,
            )?;
            check_nat_sentinel(value, &dts, reso)?;
        }
        let mut obj = TsObject {
            dts,
            value,
            tz: None,
            fold: 0,
            reso,
        };
        maybe_localize_tso(&mut obj, tz, reso)?;
        return Ok(obj);
    }
    let (fields, bestunit, nanos, quarter) = parse_datetime_string(ts)?;
    if quarter && !warned_quarter.as_deref().copied().unwrap_or(false) {
        crate::warn::warn(
            "Pandas4Warning",
            format!(
                "Parsing '{ts}' as a quarterly string is deprecated and will be removed in a \
                 future version. Use pd.Period('{ts}').to_timestamp(), or a PeriodIndex for \
                 indexing, instead."
            ),
        );
        if let Some(flag) = warned_quarter {
            *flag = true;
        }
    }
    let reso = string_reso(bestunit);
    convert_datetime_to_tsobject(&fields, tz, nanos, reso)
}

/// Whether `convert_str_to_tsobject(ts, ...)` reaches `parse_datetime_string` (sets
/// `parsed_by_dateutil`): the text is no `NaT` text, not `"now"` or `"today"` and no
/// ISO 8601 string.
pub(crate) fn parsed_by_dateutil(ts: &str) -> bool {
    !(ts.is_empty()
        || is_nat_string(ts)
        || ts == "now"
        || ts == "today"
        || parse_iso_8601(ts).is_some())
}

/// `_adjust_tsobject_tz_using_offset(obj, tz)`.
fn adjust_tsobject_tz_using_offset(obj: &mut TsObject, tz: &Zone) -> PdResult<()> {
    let ps = obj.dts.ps;
    let info = Localizer::new(Some(tz), obj.reso)?;
    if !info.is_utc() {
        obj.fold = info.utc_to_local(obj.value)?.1;
    }
    let naive = Naive::new(
        obj.dts.year,
        i64::from(obj.dts.month),
        i64::from(obj.dts.day),
        i64::from(obj.dts.hour),
        i64::from(obj.dts.min),
        i64::from(obj.dts.sec),
        i64::from(obj.dts.us),
    )?;
    let fields = DtFields::of_naive(naive, obj.fold, obj.tz.clone());
    let moved = astimezone(&fields, tz)?;
    obj.dts = moved.dts;
    obj.tz = moved.tz;
    obj.dts.ps = ps;
    obj.dts.check_bounds(obj.reso)?;
    check_overflows(obj)
}

/// `_does_string_look_like_datetime(py_string)`.
fn looks_like_datetime(s: &str) -> bool {
    let b = s.as_bytes();
    if b.is_empty() {
        return true;
    }
    if b[0] == b'0' {
        return true;
    }
    if matches!(s, "a" | "A" | "m" | "M" | "p" | "P" | "t" | "T") {
        return false;
    }
    match whole_float(b) {
        Some(x) => x >= 1000.0,
        None => true,
    }
}

/// `precise_xstrtod(buf, &end, '.', 'e', '\0', skip_trailing=1)` where it reads the whole
/// string: the value, `None` where it stops early.
fn whole_float(b: &[u8]) -> Option<f64> {
    let space = |c: u8| matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r');
    let mut p = 0;
    while p < b.len() && space(b[p]) {
        p += 1;
    }
    let start = p;
    if p < b.len() && (b[p] == b'+' || b[p] == b'-') {
        p += 1;
    }
    let digits_from = |mut i: usize| {
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        i
    };
    let int_end = digits_from(p);
    let mut end = int_end;
    let mut has_digits = int_end > p;
    if end < b.len() && b[end] == b'.' {
        let frac_end = digits_from(end + 1);
        has_digits |= frac_end > end + 1;
        end = frac_end;
    }
    if !has_digits {
        return None;
    }
    if end < b.len() && (b[end] == b'e' || b[end] == b'E') {
        let mut q = end + 1;
        if q < b.len() && (b[q] == b'+' || b[q] == b'-') {
            q += 1;
        }
        let exp_end = digits_from(q);
        if exp_end > q {
            end = exp_end;
        }
    }
    let text = std::str::from_utf8(&b[start..end]).ok()?;
    let value: f64 = text.parse().ok()?;
    let mut rest = end;
    while rest < b.len() && space(b[rest]) {
        rest += 1;
    }
    (rest == b.len()).then_some(value)
}

/// `_does_string_look_like_time(parse_string)`.
fn looks_like_time(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() < 4 {
        return false;
    }
    let (hour, minute) = if b[1] == b':' {
        (getdigit(b[0], -1), parse_2digit(&b[2..]))
    } else if b[2] == b':' {
        (parse_2digit(b), parse_2digit(&b[3..]))
    } else {
        (-1, -1)
    };
    (0..=23).contains(&hour) && (0..=59).contains(&minute)
}

/// `getdigit_ascii(c, default)`.
fn getdigit(c: u8, default: i32) -> i32 {
    if c.is_ascii_digit() {
        i32::from(c - b'0')
    } else {
        default
    }
}

fn byte(b: &[u8], i: usize) -> u8 {
    b.get(i).copied().unwrap_or(0)
}

fn parse_1digit(b: &[u8]) -> i32 {
    getdigit(byte(b, 0), -10)
}

fn parse_2digit(b: &[u8]) -> i32 {
    getdigit(byte(b, 0), -10) * 10 + getdigit(byte(b, 1), -100)
}

fn parse_4digit(b: &[u8]) -> i32 {
    getdigit(byte(b, 0), -10) * 1000
        + getdigit(byte(b, 1), -100) * 100
        + getdigit(byte(b, 2), -1000) * 10
        + getdigit(byte(b, 3), -10000)
}

/// `_parse_delimited_date(date_string, dayfirst=False)`.
fn parse_delimited_date(s: &str) -> PdResult<Option<(Naive, NpyUnit)>> {
    let b = s.as_bytes();
    // `strchr(" /-.", ch)` also finds the terminating NUL.
    let delim = |i: usize| {
        b.get(i)
            .is_some_and(|c| matches!(c, b' ' | b'/' | b'-' | b'.' | 0))
    };
    let (month, day, year, unit, can_swap) = if b.len() == 10 && delim(2) && delim(5) {
        (
            parse_2digit(b),
            parse_2digit(&b[3..]),
            parse_4digit(&b[6..]),
            NpyUnit::Day,
            true,
        )
    } else if b.len() == 9 && delim(1) && delim(4) {
        (
            parse_1digit(b),
            parse_2digit(&b[2..]),
            parse_4digit(&b[5..]),
            NpyUnit::Day,
            true,
        )
    } else if b.len() == 9 && delim(2) && delim(4) {
        (
            parse_2digit(b),
            parse_1digit(&b[3..]),
            parse_4digit(&b[5..]),
            NpyUnit::Day,
            true,
        )
    } else if b.len() == 8 && delim(1) && delim(3) {
        (
            parse_1digit(b),
            parse_1digit(&b[2..]),
            parse_4digit(&b[4..]),
            NpyUnit::Day,
            true,
        )
    } else if b.len() == 7 && delim(2) {
        if b[2] == b'.' {
            return Ok(None);
        }
        (
            parse_2digit(b),
            1,
            parse_4digit(&b[3..]),
            NpyUnit::Month,
            false,
        )
    } else {
        return Ok(None);
    };
    if month < 0 || day < 0 || year < 1000 {
        return Ok(None);
    }
    if (1..=31).contains(&month) && (1..=31).contains(&day) && (month <= 12 || day <= 12) {
        let (month, day) = if month > 12 && can_swap {
            (day, month)
        } else {
            (month, day)
        };
        let naive = Naive::new(
            i64::from(year),
            i64::from(month),
            i64::from(day),
            0,
            0,
            0,
            0,
        )?;
        return Ok(Some((naive, unit)));
    }
    Err(PdError::date_parse(format!(
        "Invalid date specified ({month}/{day})"
    )))
}

const MONTH_ABBR: [&str; 12] = [
    "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
];

/// `datetime.strptime(s, pat)` for `%Y-%m`, `%b %Y` and `%b-%Y` (C locale): year and month.
fn strptime_month(s: &str, pat: &str) -> Option<(i64, i64)> {
    let chars: Vec<char> = s.chars().collect();
    let year_at = |i: usize| -> Option<(i64, usize)> {
        let digits: Vec<u32> = chars
            .get(i..i + 4)?
            .iter()
            .map(|&c| pystr::decimal_value(c))
            .collect::<Option<_>>()?;
        Some((
            digits.iter().fold(0_i64, |acc, &d| acc * 10 + i64::from(d)),
            i + 4,
        ))
    };
    let month_num_at = |i: usize| -> Option<(i64, usize)> {
        // `(?P<m>1[0-2]|0[1-9]|[1-9])`, first alternative first.
        let d = |k: usize| chars.get(k).and_then(|&c| pystr::decimal_value(c));
        match (d(i), d(i + 1)) {
            (Some(1), Some(n @ 0..=2)) => Some((10 + i64::from(n), i + 2)),
            (Some(0), Some(n @ 1..=9)) => Some((i64::from(n), i + 2)),
            (Some(n @ 1..=9), _) => Some((i64::from(n), i + 1)),
            _ => None,
        }
    };
    let month_abbr_at = |i: usize| -> Option<(i64, usize)> {
        let text: String = chars.get(i..i + 3)?.iter().collect();
        let upper = pystr::upper(&text);
        let m = MONTH_ABBR.iter().position(|a| *a == upper)?;
        Some((i64::try_from(m).ok()? + 1, i + 3))
    };
    let (year, month, end) = match pat {
        "%Y-%m" => {
            let (y, i) = year_at(0)?;
            (*chars.get(i)? == '-').then_some(())?;
            let (m, j) = month_num_at(i + 1)?;
            (y, m, j)
        }
        _ => {
            let sep = if pat == "%b %Y" { ' ' } else { '-' };
            let (m, i) = month_abbr_at(0)?;
            (*chars.get(i)? == sep).then_some(())?;
            let (y, j) = year_at(i + 1)?;
            (y, m, j)
        }
    };
    (end == chars.len() && year >= 1).then_some((year, month))
}

/// `_parse_dateabbr_string(date_string, _DEFAULT_DATETIME, None)`; `Ok(None)` where it
/// raises a `ValueError` that `parse_datetime_string` passes over.
fn parse_dateabbr_string(s: &str) -> PdResult<Option<(Naive, NpyUnit, bool)>> {
    let upper = pystr::upper(s);
    let chars: Vec<char> = upper.chars().collect();
    let date_len = chars.len();
    let default_with = |year: i64, month: i64| Naive::new(year, month, 1, 0, 0, 0, 0).ok();
    if date_len == 4
        && let Ok(year) = pystr::int(&upper)
        && let Some(naive) = pyint::c_int(&year)
            .ok()
            .and_then(|y| default_with(i64::from(y), 1))
    {
        return Ok(Some((naive, NpyUnit::Year, false)));
    }
    if (4..=7).contains(&date_len) {
        let b = upper.as_bytes();
        // `PyUnicode_AsUTF8AndSize(date_string, &date_len)`: from here on the shape checks
        // measure UTF-8 bytes, while indexing and slicing count characters.
        let date_len_chars = date_len;
        let date_len = b.len();
        let int_of = |text: String| pystr::int(&text).ok().and_then(|v| v.to_i64());
        let tail =
            |n: usize| -> String { chars[date_len_chars.saturating_sub(n)..].iter().collect() };
        let head = |n: usize| -> String { chars[..n.min(date_len_chars)].iter().collect() };
        let q_index = chars[1..date_len_chars.min(6)]
            .iter()
            .position(|&c| c == 'Q')
            .map(|i| i + 1);
        let found = match q_index {
            Some(1) => {
                let quarter = parse_1digit(b);
                let year = if date_len == 4 || (date_len == 5 && chars[2] == '-') {
                    int_of(tail(2)).map(|y| 2000 + y)
                } else if date_len == 6 || (date_len == 7 && chars[2] == '-') {
                    int_of(tail(4))
                } else {
                    None
                };
                year.map(|y| (i64::from(quarter), y))
            }
            Some(i @ (2 | 3)) => {
                if date_len == 4 || (date_len == 5 && chars[i - 1] == '-') {
                    let quarter = parse_1digit(&b[b.len() - 1..]);
                    int_of(head(2)).map(|y| (i64::from(quarter), 2000 + y))
                } else {
                    None
                }
            }
            Some(i @ (4 | 5)) => {
                if date_len == 6 || (date_len == 7 && chars[i - 1] == '-') {
                    let quarter = parse_1digit(&b[b.len() - 1..]);
                    int_of(head(4)).map(|y| (i64::from(quarter), y))
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some((quarter, year)) = found {
            if !(1..=4).contains(&quarter) {
                return Err(PdError::date_parse(format!(
                    "Incorrect quarterly string is given, quarter must be between 1 and 4: {upper}"
                )));
            }
            if let Some(naive) = default_with(year, (quarter - 1) * 3 + 1) {
                return Ok(Some((naive, NpyUnit::Month, true)));
            }
        }
    }
    for pat in ["%Y-%m", "%b %Y", "%b-%Y"] {
        if let Some((year, month)) = strptime_month(&upper, pat)
            && let Some(naive) = default_with(year, month)
        {
            return Ok(Some((naive, NpyUnit::Month, false)));
        }
    }
    Ok(None)
}

/// `parse_datetime_string(date_string, dayfirst=False, yearfirst=False)`: the fields of
/// the `datetime`, the best unit and the nanoseconds.
///
/// # Errors
///
/// `ValueError` and `DateParseError` as pandas raises them.
fn parse_datetime_string(s: &str) -> PdResult<(DtFields, NpyUnit, i32, bool)> {
    if !looks_like_datetime(s) {
        return Err(PdError::value(format!(
            "Given date string \"{s}\" not likely a datetime"
        )));
    }
    if looks_like_time(s) {
        let (now, fold) = eos_time::datetime::naive_now_fold()?;
        let default = Naive {
            hour: 0,
            minute: 0,
            second: 0,
            microsecond: 0,
            ..now
        };
        let (fields, unit, nanos) = dateutil_parse(s, default, fold)?;
        return Ok((fields, unit, nanos, false));
    }
    if let Some((naive, unit)) = parse_delimited_date(s)? {
        return Ok((DtFields::of_naive(naive, 0, None), unit, 0, false));
    }
    if let Some((naive, unit, quarter)) = parse_dateabbr_string(s)? {
        return Ok((DtFields::of_naive(naive, 0, None), unit, 0, quarter));
    }
    if s.trim_start_matches(pystr::is_space).starts_with('-') {
        return Err(PdError::date_parse(format!(
            "Unknown datetime string format, unable to parse: {s}"
        )));
    }
    let default = Naive::new(1, 1, 1, 0, 0, 0, 0)?;
    let (fields, unit, nanos) = dateutil_parse(s, default, 0)?;
    Ok((fields, unit, nanos, false))
}

/// `_find_subsecond_reso(timestr, &nanos)`.
fn find_subsecond_reso(s: &str) -> (NpyUnit, i32) {
    let chars: Vec<char> = s.chars().collect();
    let d = |i: usize| {
        chars
            .get(i)
            .is_some_and(|&c| pystr::decimal_value(c).is_some())
    };
    // `\d:\d{2}:\d{2}\.(?P<frac>\d+)`, the first match.
    let found = (0..chars.len()).find(|&i| {
        d(i) && chars.get(i + 1) == Some(&':')
            && d(i + 2)
            && d(i + 3)
            && chars.get(i + 4) == Some(&':')
            && d(i + 5)
            && d(i + 6)
            && chars.get(i + 7) == Some(&'.')
            && d(i + 8)
    });
    let Some(i) = found else {
        return (NpyUnit::Second, 0);
    };
    let frac: Vec<u32> = chars[i + 8..]
        .iter()
        .map_while(|&c| pystr::decimal_value(c))
        .collect();
    let value = |digits: &[u32]| {
        digits
            .iter()
            .fold(0_i32, |acc, &x| acc * 10 + i32::try_from(x).unwrap_or(0))
    };
    if frac.len() <= 3 {
        (NpyUnit::Milli, 0)
    } else if frac.len() > 6 {
        if frac[6..].iter().all(|&x| x == 0) {
            (NpyUnit::Nano, 0)
        } else if frac.len() <= 9 {
            let mut digits = frac[6..].to_vec();
            digits.resize(3, 0);
            (NpyUnit::Nano, value(&digits))
        } else {
            (NpyUnit::Nano, value(&frac[6..9]))
        }
    } else {
        (NpyUnit::Micro, 0)
    }
}

/// `dateutil_parse(timestr, default, ignoretz=False, dayfirst=False, yearfirst=False)`.
fn dateutil_parse(s: &str, default: Naive, fold: u8) -> PdResult<(DtFields, NpyUnit, i32)> {
    let res = match dateutil::parse_fields(s, false, false) {
        Ok(res) => res,
        Err(e) if e.kind == Kind::InvalidOperation => None,
        Err(e) => return Err(e.into()),
    };
    let Some(res) = res else {
        return Err(PdError::date_parse(format!(
            "Unknown datetime string format, unable to parse: {s}"
        )));
    };
    let fields: [(&Option<BigInt>, NpyUnit); 7] = [
        (&res.year, NpyUnit::Year),
        (&res.month, NpyUnit::Month),
        (&res.day, NpyUnit::Day),
        (&res.hour, NpyUnit::Hour),
        (&res.minute, NpyUnit::Minute),
        (&res.second, NpyUnit::Second),
        (&res.microsecond, NpyUnit::Micro),
    ];
    let Some(mut reso) = fields
        .iter()
        .rev()
        .find(|(v, _)| v.is_some())
        .map(|(_, u)| *u)
    else {
        return Err(PdError::date_parse(format!(
            "Unable to parse datetime string: {s}"
        )));
    };
    let mut nanos = 0;
    if reso == NpyUnit::Micro
        && res
            .microsecond
            .as_ref()
            .is_some_and(|us| us.divmod_i64(1000).1 == 0)
    {
        (reso, nanos) = find_subsecond_reso(s);
    }
    // `default.replace(**repl)`: each value a C int, then the range checks.
    let build = || -> eos_time::error::PyResult<Naive> {
        let pick = |v: &Option<BigInt>, d: i64| -> eos_time::error::PyResult<i64> {
            v.as_ref().map_or(Ok(d), |v| pyint::c_int(v).map(i64::from))
        };
        let year = pick(&res.year, default.year)?;
        let month = pick(&res.month, i64::from(default.month))?;
        let day = pick(&res.day, i64::from(default.day))?;
        let hour = pick(&res.hour, i64::from(default.hour))?;
        let minute = pick(&res.minute, i64::from(default.minute))?;
        let second = pick(&res.second, i64::from(default.second))?;
        let microsecond = pick(&res.microsecond, i64::from(default.microsecond))?;
        Naive::new(year, month, day, hour, minute, second, microsecond)
    };
    let naive = match build() {
        Ok(n) => n,
        Err(e) if e.kind == Kind::OverflowError => {
            return Err(
                PdError::oob_datetime(format!("Parsing \"{s}\" to datetime overflows"))
                    .from_cause(e.into()),
            );
        }
        Err(e) if e.is_value_error() => {
            return Err(PdError::date_parse(format!("{}: {s}", e.message)).from_cause(e.into()));
        }
        Err(e) => return Err(e.into()),
    };
    if res.weekday.is_some() && res.day.as_ref().is_none_or(BigInt::is_zero) {
        return Err(PdError::value(
            "Parsing datetimes with weekday but no day information is not supported",
        ));
    }
    let zone = match &res.tzoffset {
        Some(offset) if offset.is_zero() => Some(Zone::utc()),
        Some(offset) => {
            let seconds = offset.to_i64().filter(|s| s.unsigned_abs() < 86_400);
            let Some(seconds) = seconds else {
                return Err(PdError::value(format!(
                    "Parsed string \"{s}\" gives an invalid tzoffset, which must be between \
                     -timedelta(hours=24) and timedelta(hours=24)"
                )));
            };
            Some(Zone::DateutilOffset(DateutilOffset {
                name: res.tzname.clone(),
                offset: seconds,
            }))
        }
        None => match res.tzname.as_deref() {
            Some(name) if !name.is_empty() && is_local_tzname(name)? => {
                return Err(PdError::value(format!(
                    "Parsing '{name}' as tzlocal (dependent on system timezone) is no longer \
                     supported. Pass the 'tz' keyword or call tz_localize after construction \
                     instead"
                )));
            }
            Some(name) => {
                return Err(PdError::value(format!(
                    "Parsed string \"{s}\" included an unrecognized timezone \"{name}\"."
                )));
            }
            _ => None,
        },
    };
    Ok((DtFields::of_naive(naive, fold, zone), reso, nanos))
}

/// `dateutil_parse(dt_str, default=datetime(1970, 1, 1))` as `guess_datetime_format`
/// calls it: the fields and zone of the parsed `datetime`.
pub(crate) fn dateutil_parse_for_guess(s: &str) -> PdResult<DtFields> {
    let default = Naive::new(1970, 1, 1, 0, 0, 0, 0)?;
    Ok(dateutil_parse(s, default, 0)?.0)
}

/// `name in time.tzname` in the process of the context.
fn is_local_tzname(name: &str) -> PdResult<bool> {
    let module = eos_time::context::current().time_module()?;
    Ok(name == module.tzname.0 || name == module.tzname.1)
}
