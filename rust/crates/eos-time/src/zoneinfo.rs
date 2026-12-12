//! Port of CPython's `zoneinfo` time zone model (C module `_zoneinfo`).
//!
//! Python reference: `Lib/zoneinfo/_common.py:load_data` (TZif reader) and
//! `Modules/_zoneinfo.c` of CPython 3.13.13 (`load_data`, `utcoff_to_dstoff`,
//! `ts_to_local`, `find_ttinfo`, `zoneinfo_fromutc`, `parse_tz_str` and the
//! transition rules). The C module is what runs in the reference, so its
//! behaviour is ported, including the inferred DST offsets
//! (`utcoff_to_dstoff`) and the fold handling after the last transition.

use crate::error::{PyError, PyResult};

/// One local time type: `_ttinfo` of `_zoneinfo.c`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TtInfo {
    /// UTC offset in seconds.
    pub utcoff: i64,
    /// DST offset in seconds (as inferred by `utcoff_to_dstoff`).
    pub dstoff: i64,
    /// Abbreviation such as `CET`.
    pub tzname: String,
}

/// Transition rule of a POSIX TZ string (`CalendarRule` / `DayRule`).
#[derive(Clone, Debug)]
enum Rule {
    /// `Mm.w.d[/time]`.
    Calendar {
        month: i64,
        week: i64,
        day: i64,
        hour: i64,
        minute: i64,
        second: i64,
    },
    /// `Jn[/time]` (julian) or `n[/time]`.
    Day {
        julian: bool,
        day: i64,
        hour: i64,
        minute: i64,
        second: i64,
    },
}

/// `DAYS_IN_MONTH` / `DAYS_BEFORE_MONTH` of `_zoneinfo.c`.
const DAYS_IN_MONTH: [i64; 13] = [-1, 31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
const DAYS_BEFORE_MONTH: [i64; 13] = [-1, 0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
const EPOCHORDINAL: i64 = 719_163;

/// `_zoneinfo.c:is_leap_year`.
fn is_leap_year(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// `_zoneinfo.c:ymd_to_ord` (C int arithmetic; years 1..=9999 only).
fn ymd_to_ord(y: i64, m: i64, d: i64) -> i64 {
    let y = y - 1;
    let days_before_year = (y * 365) + (y / 4) - (y / 100) + (y / 400);
    let mut yearday = DAYS_BEFORE_MONTH[m as usize];
    if m > 2 && is_leap_year(y + 1) {
        yearday += 1;
    }
    days_before_year + yearday + d
}

impl Rule {
    /// `calendarrule_year_to_timestamp` / `dayrule_year_to_timestamp`.
    fn year_to_timestamp(&self, year: i64) -> i64 {
        match *self {
            Rule::Calendar {
                month,
                week,
                day,
                hour,
                minute,
                second,
            } => {
                let first_day = (ymd_to_ord(year, month, 1) + 6) % 7;
                let mut days_in_month = DAYS_IN_MONTH[month as usize];
                if month == 2 && is_leap_year(year) {
                    days_in_month += 1;
                }
                let mut month_day = (day - (first_day + 1)) % 7;
                if month_day < 0 {
                    month_day += 7;
                }
                month_day += 1;
                month_day += (week - 1) * 7;
                if month_day > days_in_month {
                    month_day -= 7;
                }
                let ordinal = ymd_to_ord(year, month, month_day) - EPOCHORDINAL;
                ordinal * 86400 + hour * 3600 + minute * 60 + second
            }
            Rule::Day {
                julian,
                day,
                hour,
                minute,
                second,
            } => {
                let days_before_year = ymd_to_ord(year, 1, 1) - EPOCHORDINAL - 1;
                let mut day = day;
                if julian && day >= 59 && is_leap_year(year) {
                    day += 1;
                }
                (days_before_year + day) * 86400 + hour * 3600 + minute * 60 + second
            }
        }
    }
}

/// `_tzrule`: the rule after the last transition.
#[derive(Clone, Debug)]
pub struct TzRule {
    std: TtInfo,
    dst: Option<TtInfo>,
    dst_diff: i64,
    start: Option<Rule>,
    end: Option<Rule>,
}

impl TzRule {
    fn std_only(&self) -> bool {
        self.dst.is_none()
    }

    /// The standard-time type of the rule.
    pub fn std(&self) -> &TtInfo {
        &self.std
    }

    /// The daylight-saving type of the rule, `None` for a rule of standard time only.
    pub fn dst(&self) -> Option<&TtInfo> {
        self.dst.as_ref()
    }

    /// `tzrule_transitions`: the local wall times (seconds since 1970) at which DST
    /// starts and ends in `year`, `(0, 0)` for a rule of standard time only.
    pub fn transitions(&self, year: i64) -> (i64, i64) {
        let start = self.start.as_ref().map_or(0, |r| r.year_to_timestamp(year));
        let end = self.end.as_ref().map_or(0, |r| r.year_to_timestamp(year));
        (start, end)
    }

    /// `find_tzrule_ttinfo`.
    fn find_ttinfo(&self, ts: i64, fold: u8, year: i64) -> &TtInfo {
        let Some(dst) = &self.dst else {
            return &self.std;
        };
        let (mut start, mut end) = self.transitions(year);
        if (fold == 1) == (self.dst_diff >= 0) {
            end -= self.dst_diff;
        } else {
            start += self.dst_diff;
        }
        let isdst = if start < end {
            ts >= start && ts < end
        } else {
            ts < end || ts >= start
        };
        if isdst { dst } else { &self.std }
    }

    /// `find_tzrule_ttinfo_fromutc`.
    fn find_ttinfo_fromutc(&self, ts: i64, year: i64) -> (&TtInfo, u8) {
        let Some(dst) = &self.dst else {
            return (&self.std, 0);
        };
        let (mut start, mut end) = self.transitions(year);
        start -= self.std.utcoff;
        end -= dst.utcoff;
        let isdst = if start < end {
            ts >= start && ts < end
        } else {
            ts < end || ts >= start
        };
        let (ambig_start, ambig_end) = if self.dst_diff > 0 {
            (end, end + self.dst_diff)
        } else {
            (start, start - self.dst_diff)
        };
        let fold = u8::from(ts >= ambig_start && ts < ambig_end);
        (if isdst { dst } else { &self.std }, fold)
    }
}

/// Parsed and derived data of one zone: the C struct `PyZoneInfo_ZoneInfo`.
#[derive(Clone, Debug)]
pub struct ZoneData {
    trans_list_utc: Vec<i64>,
    trans_list_wall: [Vec<i64>; 2],
    ttinfos: Vec<TtInfo>,
    trans_idx: Vec<usize>,
    ttinfo_before: Option<usize>,
    tzrule_after: TzRule,
    /// `fixed_offset`: the zone has a single constant offset.
    pub fixed_offset: bool,
}

/// Big-endian reader over a byte slice (the `fobj` of `_common.load_data`).
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn read(&mut self, n: usize) -> &'a [u8] {
        let start = self.pos.min(self.data.len());
        let end = self.pos.saturating_add(n).min(self.data.len());
        self.pos = self.pos.saturating_add(n);
        &self.data[start..end]
    }

    fn exact(&mut self, n: usize) -> PyResult<&'a [u8]> {
        let bytes = self.read(n);
        if bytes.len() == n {
            Ok(bytes)
        } else {
            Err(PyError::new(
                crate::error::Kind::StructError,
                format!("unpack requires a buffer of {n} bytes"),
            ))
        }
    }

    fn i32(&mut self) -> PyResult<i64> {
        let b = self.exact(4)?;
        Ok(i64::from(i32::from_be_bytes([b[0], b[1], b[2], b[3]])))
    }

    fn i64(&mut self) -> PyResult<i64> {
        let b = self.exact(8)?;
        Ok(i64::from_be_bytes([
            b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7],
        ]))
    }
}

/// `_TZifHeader`.
struct Header {
    version: u32,
    isutcnt: usize,
    isstdcnt: usize,
    leapcnt: usize,
    timecnt: usize,
    typecnt: usize,
    charcnt: usize,
}

/// `repr(b)` of a `bytes` value (header and TZ string error messages).
fn bytes_repr(b: &[u8]) -> String {
    let quote = if b.contains(&b'\'') && !b.contains(&b'"') {
        '"'
    } else {
        '\''
    };
    let mut out = format!("b{quote}");
    for &c in b {
        match c {
            b'\\' => out.push_str("\\\\"),
            b'\t' => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            _ if char::from(c) == quote => {
                out.push('\\');
                out.push(quote);
            }
            0x20..=0x7e => out.push(char::from(c)),
            _ => out.push_str(&format!("\\x{c:02x}")),
        }
    }
    out.push(quote);
    out
}

/// `_TZifHeader.from_file`.
fn read_header(r: &mut Reader<'_>) -> PyResult<Header> {
    if r.read(4) != b"TZif" {
        return Err(PyError::value("Invalid TZif file: magic not found"));
    }
    let v = r.read(1);
    let version = match v {
        [0] => 1,
        [c] if c.is_ascii_digit() => u32::from(c - b'0'),
        _ => {
            return Err(PyError::value(format!(
                "invalid literal for int() with base 10: {}",
                bytes_repr(v)
            )));
        }
    };
    r.read(15);
    // struct.unpack(">6l", stream.read(24)): one check of all 24 bytes.
    let mut fields = Reader {
        data: r.exact(24)?,
        pos: 0,
    };
    let mut counts = [0usize; 6];
    for c in &mut counts {
        *c = usize::try_from(fields.i32()?).unwrap_or(0);
    }
    Ok(Header {
        version,
        isutcnt: counts[0],
        isstdcnt: counts[1],
        leapcnt: counts[2],
        timecnt: counts[3],
        typecnt: counts[4],
        charcnt: counts[5],
    })
}

/// Raw content of a TZif file: the tuple `_common.load_data` returns.
struct RawTzif {
    trans_idx: Vec<usize>,
    trans_list_utc: Vec<i64>,
    utcoff: Vec<i64>,
    isdst: Vec<bool>,
    abbr: Vec<String>,
    tz_str: Option<Vec<u8>>,
}

/// `_common.py:load_data`.
fn load_raw(data: &[u8]) -> PyResult<RawTzif> {
    let mut r = Reader { data, pos: 0 };
    let mut header = read_header(&mut r)?;
    let time_size = if header.version == 1 {
        4
    } else {
        let skip = header.timecnt * 5
            + header.typecnt * 6
            + header.charcnt
            + header.leapcnt * 8
            + header.isstdcnt
            + header.isutcnt;
        r.pos += skip;
        header = read_header(&mut r)?;
        8
    };
    let mut trans_list_utc = Vec::with_capacity(header.timecnt);
    let mut trans_idx = Vec::with_capacity(header.timecnt);
    if header.timecnt > 0 {
        for _ in 0..header.timecnt {
            trans_list_utc.push(if time_size == 4 { r.i32()? } else { r.i64()? });
        }
        for &b in r.exact(header.timecnt)? {
            trans_idx.push(usize::from(b));
        }
        let max = trans_idx.iter().copied().max().unwrap_or(0);
        if max >= header.typecnt {
            return Err(PyError::value(format!(
                "Invalid transition index found while reading TZif: {max}"
            )));
        }
    }
    let mut utcoff = Vec::with_capacity(header.typecnt);
    let mut isdst = Vec::with_capacity(header.typecnt);
    let mut abbrind = Vec::with_capacity(header.typecnt);
    for _ in 0..header.typecnt {
        utcoff.push(r.i32()?);
        let b = r.exact(2)?;
        isdst.push(b[0] != 0);
        abbrind.push(usize::from(b[1]));
    }
    let abbr_chars = r.read(header.charcnt);
    let mut abbr = Vec::with_capacity(abbrind.len());
    for idx in abbrind {
        // `abbr_chars.find(b"\x00", idx)`; -1 when absent makes the slice end one early.
        let start = idx.min(abbr_chars.len());
        let end = match abbr_chars[start..].iter().position(|&c| c == 0) {
            Some(p) => start + p,
            None => abbr_chars.len().saturating_sub(1).max(start),
        };
        let text = std::str::from_utf8(&abbr_chars[start..end]).map_err(|_| {
            PyError::new(
                crate::error::Kind::UnicodeDecodeError,
                "invalid utf-8 in abbreviation",
            )
        })?;
        abbr.push(text.to_owned());
    }
    let tz_str = if header.version >= 2 {
        r.pos += header.isutcnt + header.isstdcnt + header.leapcnt * 12;
        let c = r.read(1);
        if c != b"\n" {
            return Err(PyError::new(
                crate::error::Kind::AssertionError,
                format!("{c:?}"),
            ));
        }
        let rest = &data[r.pos.min(data.len())..];
        match rest.iter().position(|&b| b == b'\n') {
            Some(p) => Some(rest[..p].to_vec()),
            None => return Err(PyError::value("Invalid TZif file: unexpected end of file")),
        }
    } else {
        None
    };
    Ok(RawTzif {
        trans_idx,
        trans_list_utc,
        utcoff,
        isdst,
        abbr,
        tz_str,
    })
}

/// `utcoff_to_dstoff`. The CPython bug of counting every type in `dst_count`
/// (instead of only DST types) is kept.
fn utcoff_to_dstoff(trans_idx: &[usize], utcoffs: &[i64], isdsts: &[bool]) -> Vec<i64> {
    let num_ttinfos = utcoffs.len();
    let num_transitions = trans_idx.len();
    let mut dstoffs = vec![0i64; num_ttinfos];
    let dst_count = num_ttinfos;
    let mut dst_found = 0usize;
    for i in 1..num_transitions {
        if dst_count == dst_found {
            break;
        }
        let idx = trans_idx[i];
        let mut comp_idx = trans_idx[i - 1];
        if !isdsts[idx] || dstoffs[idx] != 0 {
            continue;
        }
        let mut dstoff = 0;
        let utcoff = utcoffs[idx];
        if !isdsts[comp_idx] {
            dstoff = utcoff - utcoffs[comp_idx];
        }
        if dstoff == 0 && idx + 1 < num_ttinfos && i + 1 < num_transitions {
            comp_idx = trans_idx[i + 1];
            if isdsts[comp_idx] {
                continue;
            }
            dstoff = utcoff - utcoffs[comp_idx];
        }
        if dstoff != 0 {
            dst_found += 1;
            dstoffs[idx] = dstoff;
        }
    }
    if dst_found < dst_count {
        for idx in 0..num_ttinfos {
            if isdsts[idx] && dstoffs[idx] == 0 {
                dstoffs[idx] = 3600;
            }
        }
    }
    dstoffs
}

/// `ts_to_local`.
fn ts_to_local(trans_idx: &[usize], trans_utc: &[i64], utcoff: &[i64]) -> [Vec<i64>; 2] {
    let n = trans_utc.len();
    if n == 0 {
        return [Vec::new(), Vec::new()];
    }
    let mut local = [trans_utc.to_vec(), trans_utc.to_vec()];
    let (mut offset_0, mut offset_1) = if utcoff.len() > 1 {
        (utcoff[0], utcoff[trans_idx[0]])
    } else {
        (utcoff[0], utcoff[0])
    };
    if offset_1 > offset_0 {
        std::mem::swap(&mut offset_0, &mut offset_1);
    }
    local[0][0] += offset_0;
    local[1][0] += offset_1;
    for i in 1..n {
        let mut offset_0 = utcoff[trans_idx[i - 1]];
        let mut offset_1 = utcoff[trans_idx[i]];
        if offset_1 > offset_0 {
            std::mem::swap(&mut offset_1, &mut offset_0);
        }
        local[0][i] += offset_0;
        local[1][i] += offset_1;
    }
    local
}

/// `_bisect` (bisect_right).
fn bisect(value: i64, arr: &[i64]) -> usize {
    arr.partition_point(|&x| x <= value)
}

/// Cursor over a TZ string (the `const char **p` of the C parser).
struct TzStr<'a> {
    s: &'a [u8],
    p: usize,
}

impl TzStr<'_> {
    fn peek(&self) -> u8 {
        self.s.get(self.p).copied().unwrap_or(0)
    }

    /// `parse_digits`.
    fn digits(&mut self, min: usize, max: usize) -> Option<i64> {
        let mut value = 0i64;
        for i in 0..max {
            let c = self.peek();
            if !c.is_ascii_digit() {
                return if i < min { None } else { Some(value) };
            }
            value = value * 10 + i64::from(c - b'0');
            self.p += 1;
        }
        Some(value)
    }

    /// `parse_abbr`.
    fn abbr(&mut self) -> Option<String> {
        let mut ptr = self.p;
        let (start, end);
        if self.s.get(ptr) == Some(&b'<') {
            ptr += 1;
            start = ptr;
            loop {
                let c = self.s.get(ptr).copied().unwrap_or(0);
                if c == b'>' {
                    break;
                }
                if !c.is_ascii_alphabetic() && !c.is_ascii_digit() && c != b'+' && c != b'-' {
                    return None;
                }
                ptr += 1;
            }
            end = ptr;
            ptr += 1;
        } else {
            start = ptr;
            while self.s.get(ptr).is_some_and(u8::is_ascii_alphabetic) {
                ptr += 1;
            }
            end = ptr;
            if end == start {
                return None;
            }
        }
        let text = String::from_utf8_lossy(&self.s[start..end]).into_owned();
        self.p = ptr;
        Some(text)
    }

    /// `parse_transition_time`.
    fn transition_time(&mut self) -> Option<(i64, i64, i64)> {
        let saved = self.p;
        let mut sign = 1;
        let c = self.peek();
        if c == b'-' || c == b'+' {
            if c == b'-' {
                sign = -1;
            }
            self.p += 1;
        }
        let (mut minute, mut second) = (0, 0);
        let Some(hour) = self.digits(1, 3) else {
            self.p = saved;
            return None;
        };
        let hour = hour * sign;
        if self.peek() == b':' {
            self.p += 1;
            let Some(m) = self.digits(2, 2) else {
                self.p = saved;
                return None;
            };
            minute = m * sign;
            if self.peek() == b':' {
                self.p += 1;
                let Some(s) = self.digits(2, 2) else {
                    self.p = saved;
                    return None;
                };
                second = s * sign;
            }
        }
        Some((hour, minute, second))
    }

    /// `parse_tz_delta`.
    fn tz_delta(&mut self) -> Option<i64> {
        let (hours, minutes, seconds) = self.transition_time()?;
        if !(-24..=24).contains(&hours) {
            return None;
        }
        Some(-((hours * 3600) + (minutes * 60) + seconds))
    }

    /// `parse_transition_rule`.
    fn transition_rule(&mut self) -> Result<Rule, String> {
        let (mut hour, mut minute, mut second) = (2, 0, 0);
        let bad = || String::new();
        if self.peek() == b'M' {
            self.p += 1;
            let month = self.digits(1, 2).ok_or_else(bad)?;
            if self.peek() != b'.' {
                return Err(bad());
            }
            self.p += 1;
            let week = self.digits(1, 1).ok_or_else(bad)?;
            if self.peek() != b'.' {
                return Err(bad());
            }
            self.p += 1;
            let day = self.digits(1, 1).ok_or_else(bad)?;
            if self.peek() == b'/' {
                self.p += 1;
                (hour, minute, second) = self.transition_time().ok_or_else(bad)?;
            }
            if !(1..=12).contains(&month) || !(1..=5).contains(&week) || !(0..=6).contains(&day) {
                return Err(bad());
            }
            if !(-167..=167).contains(&hour) {
                return Err(bad());
            }
            Ok(Rule::Calendar {
                month,
                week,
                day,
                hour,
                minute,
                second,
            })
        } else {
            let mut julian = false;
            if self.peek() == b'J' {
                julian = true;
                self.p += 1;
            }
            let day = self.digits(1, 3).ok_or_else(bad)?;
            if self.peek() == b'/' {
                self.p += 1;
                (hour, minute, second) = self.transition_time().ok_or_else(bad)?;
            }
            if day < i64::from(julian) || day > 365 || !(-167..=167).contains(&hour) {
                return Err(bad());
            }
            Ok(Rule::Day {
                julian,
                day,
                hour,
                minute,
                second,
            })
        }
    }
}

/// `parse_tz_str` and `build_tzrule`.
fn parse_tz_str(tz_str: &[u8]) -> PyResult<TzRule> {
    let r = bytes_repr(tz_str);
    let mut p = TzStr { s: tz_str, p: 0 };
    let std_abbr = p
        .abbr()
        .ok_or_else(|| PyError::value(format!("Invalid STD format in {r}")))?;
    let std_offset = p
        .tz_delta()
        .ok_or_else(|| PyError::value(format!("Invalid STD offset in {r}")))?;
    let std = TtInfo {
        utcoff: std_offset,
        dstoff: 0,
        tzname: std_abbr,
    };
    if p.peek() == 0 {
        return Ok(TzRule {
            std,
            dst: None,
            dst_diff: 0,
            start: None,
            end: None,
        });
    }
    let dst_abbr = p
        .abbr()
        .ok_or_else(|| PyError::value(format!("Invalid DST format in {r}")))?;
    let dst_offset = if p.peek() == b',' {
        std_offset + 3600
    } else {
        p.tz_delta()
            .ok_or_else(|| PyError::value(format!("Invalid DST offset in {r}")))?
    };
    let mut rules = Vec::with_capacity(2);
    for _ in 0..2 {
        if p.peek() != b',' {
            return Err(PyError::value(format!(
                "Missing transition rules in TZ string: {r}"
            )));
        }
        p.p += 1;
        rules.push(
            p.transition_rule().map_err(|_| {
                PyError::value(format!("Malformed transition rule in TZ string: {r}"))
            })?,
        );
    }
    if p.peek() != 0 {
        return Err(PyError::value(format!(
            "Extraneous characters at end of TZ string: {r}"
        )));
    }
    let dst_diff = dst_offset - std_offset;
    let end = rules.pop();
    let start = rules.pop();
    Ok(TzRule {
        std,
        dst: Some(TtInfo {
            utcoff: dst_offset,
            dstoff: dst_diff,
            tzname: dst_abbr,
        }),
        dst_diff,
        start,
        end,
    })
}

/// Seconds of local wall time since 1970-01-01: `get_local_timestamp`.
pub fn local_timestamp(
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
    second: u32,
) -> i64 {
    (ymd_to_ord(year, i64::from(month), i64::from(day)) - EPOCHORDINAL) * 86400
        + i64::from(hour) * 3600
        + i64::from(minute) * 60
        + i64::from(second)
}

impl ZoneData {
    /// Loads a TZif file: `_zoneinfo.c:load_data`.
    pub fn from_tzif(data: &[u8]) -> PyResult<Self> {
        let raw = load_raw(data)?;
        let dstoff = utcoff_to_dstoff(&raw.trans_idx, &raw.utcoff, &raw.isdst);
        let trans_list_wall = ts_to_local(&raw.trans_idx, &raw.trans_list_utc, &raw.utcoff);
        let ttinfos: Vec<TtInfo> = raw
            .utcoff
            .iter()
            .zip(&dstoff)
            .zip(&raw.abbr)
            .map(|((&utcoff, &dstoff), name)| TtInfo {
                utcoff,
                dstoff,
                tzname: name.clone(),
            })
            .collect();
        let mut ttinfo_before = raw.isdst.iter().position(|&d| !d);
        if ttinfo_before.is_none() && !ttinfos.is_empty() {
            ttinfo_before = Some(0);
        }
        let tzrule_after = match raw.tz_str.as_deref() {
            Some(s) if !s.is_empty() => parse_tz_str(s)?,
            _ => {
                if ttinfos.is_empty() {
                    return Err(PyError::value("No time zone information found."));
                }
                let idx = raw.trans_idx.last().copied().unwrap_or(ttinfos.len() - 1);
                let tti = &ttinfos[idx];
                TzRule {
                    std: TtInfo {
                        utcoff: tti.utcoff,
                        dstoff: tti.dstoff,
                        tzname: tti.tzname.clone(),
                    },
                    dst: None,
                    dst_diff: 0,
                    start: None,
                    end: None,
                }
            }
        };
        let fixed_offset = if ttinfos.len() > 1 || !tzrule_after.std_only() {
            false
        } else if ttinfos.is_empty() {
            true
        } else {
            ttinfos[0] == tzrule_after.std
        };
        Ok(ZoneData {
            trans_list_utc: raw.trans_list_utc,
            trans_list_wall,
            ttinfos,
            trans_idx: raw.trans_idx,
            ttinfo_before,
            tzrule_after,
            fixed_offset,
        })
    }

    fn before(&self) -> &TtInfo {
        // A zone with transitions always has types (checked while loading).
        &self.ttinfos[self.ttinfo_before.unwrap_or(0)]
    }

    /// The local time type in effect at a local wall time: `find_ttinfo`.
    pub fn find_ttinfo(&self, local_ts: i64, fold: u8, year: i64) -> &TtInfo {
        let wall = &self.trans_list_wall[usize::from(fold.min(1))];
        let n = self.trans_list_utc.len();
        if n > 0 && local_ts < wall[0] {
            self.before()
        } else if n == 0 || local_ts > wall[n - 1] {
            self.tzrule_after.find_ttinfo(local_ts, fold, year)
        } else {
            let idx = bisect(local_ts, wall) - 1;
            &self.ttinfos[self.trans_idx[idx]]
        }
    }

    /// The type for a `datetime.time` (`dt=None`): `find_ttinfo` with `Py_None`.
    pub fn ttinfo_without_date(&self) -> Option<&TtInfo> {
        self.fixed_offset.then_some(&self.tzrule_after.std)
    }

    /// `zoneinfo_fromutc` without the datetime arithmetic: for UTC wall time
    /// `utc_ts` (seconds since 1970) in year `year`, the type to apply and the fold.
    pub fn fromutc(&self, utc_ts: i64, year: i64) -> (&TtInfo, u8) {
        let n = self.trans_list_utc.len();
        if n >= 1 && utc_ts < self.trans_list_utc[0] {
            (self.before(), 0)
        } else if n == 0 || utc_ts > self.trans_list_utc[n - 1] {
            let (tti, mut fold) = self.tzrule_after.find_ttinfo_fromutc(utc_ts, year);
            if n > 0 {
                let prev = if n == 1 {
                    self.before()
                } else {
                    &self.ttinfos[self.trans_idx[n - 2]]
                };
                let diff = prev.utcoff - tti.utcoff;
                if diff > 0 && utc_ts < self.trans_list_utc[n - 1] + diff {
                    fold = 1;
                }
            }
            (tti, fold)
        } else {
            let idx = bisect(utc_ts, &self.trans_list_utc);
            let (prev, tti) = if idx >= 2 {
                (
                    &self.ttinfos[self.trans_idx[idx - 2]],
                    &self.ttinfos[self.trans_idx[idx - 1]],
                )
            } else {
                (self.before(), &self.ttinfos[self.trans_idx[0]])
            };
            let shift = prev.utcoff - tti.utcoff;
            let fold = u8::from(shift > utc_ts - self.trans_list_utc[idx - 1]);
            (tti, fold)
        }
    }

    /// UTC transition instants (seconds), for tests and DST sweeps.
    pub fn transitions_utc(&self) -> &[i64] {
        &self.trans_list_utc
    }

    /// The type in effect after each transition of [`transitions_utc`](Self::transitions_utc)
    /// (`_ttinfos` of the pure-Python `zoneinfo`).
    pub fn transition_ttinfos(&self) -> impl Iterator<Item = &TtInfo> {
        self.trans_idx.iter().map(|&idx| &self.ttinfos[idx])
    }

    /// The type before the first transition (`ttinfo_before`, `_tti_before`), `None` for a
    /// file without types.
    pub fn ttinfo_before(&self) -> Option<&TtInfo> {
        self.ttinfos.get(self.ttinfo_before.unwrap_or(0))
    }

    /// The rule after the last transition (`tzrule_after`, `_tz_after`).
    pub fn rule_after(&self) -> &TzRule {
        &self.tzrule_after
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Kind;

    #[test]
    fn tz_string_rules() {
        let rule = parse_tz_str(b"CET-1CEST,M3.5.0,M10.5.0/3").unwrap();
        assert_eq!(rule.std.utcoff, 3600);
        assert_eq!(rule.dst.as_ref().unwrap().utcoff, 7200);
        // 2024-03-31 02:00 local and 2024-10-27 03:00 local.
        assert_eq!(rule.transitions(2024), (1_711_850_400, 1_729_998_000));
        assert!(parse_tz_str(b"CET-1CEST").is_err());
        assert_eq!(
            parse_tz_str(b"CET-1CEST,M3.5.0").unwrap_err().message,
            "Missing transition rules in TZ string: b'CET-1CEST,M3.5.0'"
        );
    }

    #[test]
    fn short_headers() {
        // _common.load_data(io.BytesIO(data)) in Python 3.13.
        for (data, kind, message) in [
            (
                &b"TZif"[..],
                Kind::ValueError,
                "invalid literal for int() with base 10: b''",
            ),
            (
                b"TZif2",
                Kind::StructError,
                "unpack requires a buffer of 24 bytes",
            ),
            (
                b"TZif2\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0",
                Kind::StructError,
                "unpack requires a buffer of 24 bytes",
            ),
            (
                b"TZifx",
                Kind::ValueError,
                "invalid literal for int() with base 10: b'x'",
            ),
            (
                b"TZif\x01",
                Kind::ValueError,
                "invalid literal for int() with base 10: b'\\x01'",
            ),
            (
                b"TZif'",
                Kind::ValueError,
                "invalid literal for int() with base 10: b\"'\"",
            ),
        ] {
            let e = ZoneData::from_tzif(data).unwrap_err();
            assert_eq!((e.kind, e.message.as_str()), (kind, message), "{data:?}");
        }
    }

    #[test]
    fn bisect_right() {
        assert_eq!(bisect(5, &[1, 5, 7]), 2);
        assert_eq!(bisect(0, &[1, 5, 7]), 0);
        assert_eq!(bisect(9, &[1, 5, 7]), 3);
    }
}
