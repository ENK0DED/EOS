//! The local time of the C library: glibc 2.43 `tzset` and `localtime_r`, as CPython's
//! naive `datetime` methods, `time.localtime` and the `time` module's `tzname`,
//! `timezone`, `altzone` and `daylight` use it.
//!
//! References: glibc 2.43 `time/tzset.c` (`tzset_internal`, `__tzset_parse_tz`,
//! `parse_tzname`, `parse_offset`, `parse_rule`, `compute_change`, `__tz_compute`,
//! `__tz_convert`), `time/tzfile.c` (`__tzfile_read`, `__tzfile_default`,
//! `__tzfile_compute`), `time/offtime.c` (`__offtime`); CPython 3.13.13
//! `Modules/timemodule.c` (`init_timezone`, the branch without `HAVE_DECL_TZNAME` that
//! this build uses, and `_PyTime_localtime` in `Python/pytime.c`).
//!
//! glibc reads `TZ` once per process (CPython never calls `tzset` again unless
//! `time.tzset()` is called, which nothing in EOS does):
//!
//! - unset: the file `/etc/localtime`, UTC (named `UTC`) if it cannot be read;
//! - `""`: the name `Universal`; a leading `:` is dropped;
//! - else a TZif file: an absolute path, or relative to `TZDIR` (default
//!   `/usr/share/zoneinfo`); if that fails, a POSIX TZ string such as `CET-1CEST,M3.5.0,
//!   M10.5.0/3`, `UTC+3` or `<+03>-3`. A string with a DST name but no rule takes the
//!   transitions of the file `posixrules` shifted to the given offsets, after its last
//!   transition its footer (also its names and offsets).
//!
//! [`CZone::load`] does this. [`CSource::Bundled`] reads relative names from the
//! compiled-in `tzdata` package instead of `TZDIR`, as glibc does when `TZDIR` is the
//! package's `zoneinfo` folder (the recorder sets it so for every call and applies `TZ`
//! with `time.tzset()`). That folder has no `posixrules`, so a DST name without a rule
//! takes glibc's built-in rule there; [`CSource::System`] reads the host's files.

use crate::error::{Kind, PyError, PyResult};

/// Seconds per day.
const SECS_PER_DAY: i64 = 86_400;
/// `__mon_yday`: days before each month, normal and leap year (13 entries each).
const MON_YDAY: [[i64; 13]; 2] = [
    [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334, 365],
    [0, 31, 60, 91, 121, 152, 182, 213, 244, 274, 305, 335, 366],
];
/// `TZDEFAULT`.
const TZDEFAULT: &str = "/etc/localtime";
/// `TZDIR` of the build.
const DEFAULT_TZDIR: &str = "/usr/share/zoneinfo";
/// `TZDEFRULES`.
const TZDEFRULES: &str = "posixrules";

/// Where relative TZif names are read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CSource {
    /// The file system: `TZDIR` (the value given, `None`: unset) or `/usr/share/zoneinfo`.
    System(Option<String>),
    /// The compiled-in `tzdata` package (`TZDIR` set to its `zoneinfo` folder).
    Bundled,
}

fn is_leap(y: i64) -> bool {
    y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)
}

/// `struct tm` as `localtime_r` fills it (year and month as numbers, not offsets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tm {
    /// `tm_year + 1900` (C `int` arithmetic: wraps near `INT_MAX`).
    pub year: i32,
    /// `tm_mon + 1`.
    pub month: u32,
    /// `tm_mday`.
    pub day: u32,
    /// `tm_hour`.
    pub hour: u32,
    /// `tm_min`.
    pub minute: u32,
    /// `tm_sec` (60 or more within a leap second).
    pub second: u32,
    /// `tm_wday`, Sunday 0.
    pub wday: u32,
    /// `tm_yday`.
    pub yday: u32,
    /// `tm_isdst`.
    pub isdst: bool,
    /// `tm_gmtoff`.
    pub gmtoff: i64,
    /// `tm_zone`.
    pub zone: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuleType {
    J0,
    J1,
    M,
}

#[derive(Clone, Debug)]
struct Rule {
    name: Vec<u8>,
    rtype: RuleType,
    m: u16,
    n: u16,
    d: u16,
    secs: i64,
    offset: i64,
    change: i64,
    computed_for: i32,
}

impl Rule {
    /// `memset (tz_rules, '\0', ...)`.
    fn zeroed(name: &[u8]) -> Rule {
        Rule {
            name: name.to_vec(),
            rtype: RuleType::J0,
            m: 0,
            n: 0,
            d: 0,
            secs: 0,
            offset: 0,
            change: 0,
            computed_for: 0,
        }
    }
}

#[derive(Clone, Debug)]
struct TType {
    offset: i64,
    isdst: bool,
    idx: usize,
    isstd: bool,
    isgmt: bool,
}

#[derive(Clone, Debug)]
struct TzFile {
    transitions: Vec<i64>,
    type_idxs: Vec<usize>,
    types: Vec<TType>,
    zone_names: Vec<u8>,
    leaps: Vec<(i64, i64)>,
    tzspec: Option<Vec<u8>>,
    rule_stdoff: i64,
    rule_dstoff: Option<i64>,
}

impl TzFile {
    fn name(&self, idx: usize) -> PyResult<Vec<u8>> {
        let rest = self.zone_names.get(idx..).unwrap_or(&[]);
        match rest.iter().position(|&b| b == 0) {
            Some(end) => Ok(rest[..end].to_vec()),
            None => Err(PyError::new(
                Kind::NotImplementedError,
                "a TZif file whose abbreviations do not end in NUL",
            )),
        }
    }
}

/// The state of glibc after `tzset` for one value of `TZ`.
#[derive(Clone, Debug)]
pub struct CZone {
    file: Option<TzFile>,
    rules: [Rule; 2],
}

fn decode32(b: &[u8]) -> i64 {
    i64::from(i32::from_be_bytes([b[0], b[1], b[2], b[3]]))
}

fn decode64(b: &[u8]) -> i64 {
    i64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// A cursor over the bytes of a file, as `fread` reads them.
struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let out = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(out)
    }
}

/// `__tzfile_read` on the bytes of a file: `None` where glibc goes to `lose`.
fn parse_tzfile(data: &[u8]) -> Option<TzFile> {
    let mut r = Reader { data, pos: 0 };
    let mut trans_width = 4usize;
    loop {
        let head = r.take(44)?;
        if &head[..4] != b"TZif" {
            return None;
        }
        let count = |i: usize| -> Option<usize> {
            usize::try_from(decode32(&head[20 + 4 * i..24 + 4 * i])).ok()
        };
        // tzh_ttisutcnt, tzh_ttisstdcnt, tzh_leapcnt, tzh_timecnt, tzh_typecnt, tzh_charcnt
        let num_isgmt = count(0)?;
        let num_isstd = count(1)?;
        let num_leaps = count(2)?;
        let num_transitions = count(3)?;
        let num_types = count(4)?;
        let chars = count(5)?;
        if num_isstd > num_types || num_isgmt > num_types {
            return None;
        }
        if trans_width == 4 && head[4] != 0 {
            trans_width = 8;
            let to_skip =
                num_transitions * 5 + num_types * 6 + chars + num_leaps * 8 + num_isstd + num_isgmt;
            // fseek past the end succeeds; the next fread fails.
            r.pos = r.pos.saturating_add(to_skip);
            continue;
        }
        let mut tzspec_len = 0usize;
        if trans_width == 8 {
            let rem = data.len().checked_sub(r.pos)?;
            let body = num_transitions * 9 + num_types * 6 + chars;
            if rem < body {
                return None;
            }
            tzspec_len = rem - body;
            if tzspec_len < num_leaps * 12 {
                return None;
            }
            tzspec_len -= num_leaps * 12;
            if tzspec_len < num_isstd {
                return None;
            }
            tzspec_len -= num_isstd;
            if tzspec_len == 0 || tzspec_len - 1 < num_isgmt {
                return None;
            }
            tzspec_len -= num_isgmt + 1;
            if tzspec_len == 0 {
                return None;
            }
        }
        let raw = r.take(num_transitions * trans_width)?;
        let idxs = r.take(num_transitions)?;
        let type_idxs: Vec<usize> = idxs.iter().map(|&b| usize::from(b)).collect();
        if type_idxs.iter().any(|&t| t >= num_types) {
            return None;
        }
        let transitions: Vec<i64> = raw
            .chunks(trans_width)
            .map(|c| {
                if trans_width == 4 {
                    decode32(c)
                } else {
                    decode64(c)
                }
            })
            .collect();
        let mut types = Vec::with_capacity(num_types);
        for _ in 0..num_types {
            let x = r.take(6)?;
            if x[4] > 1 || usize::from(x[5]) > chars {
                return None;
            }
            types.push(TType {
                offset: decode32(&x[..4]),
                isdst: x[4] == 1,
                idx: usize::from(x[5]),
                isstd: false,
                isgmt: false,
            });
        }
        let zone_names = r.take(chars)?.to_vec();
        let mut leaps = Vec::with_capacity(num_leaps);
        for _ in 0..num_leaps {
            let t = r.take(trans_width)?;
            let t = if trans_width == 4 {
                decode32(t)
            } else {
                decode64(t)
            };
            let change = decode32(r.take(4)?);
            leaps.push((t, change));
        }
        for ty in types.iter_mut().take(num_isstd) {
            ty.isstd = r.take(1)?[0] != 0;
        }
        for ty in types.iter_mut().take(num_isgmt) {
            ty.isgmt = r.take(1)?[0] != 0;
        }
        let mut tzspec = None;
        if trans_width == 8 {
            let nl = r.take(1);
            let body = r.take(tzspec_len - 1);
            if let (Some([b'\n']), Some(body)) = (nl, body) {
                let end = body.iter().position(|&b| b == 0).unwrap_or(body.len());
                tzspec = Some(body[..end].to_vec());
            }
        }
        if tzspec.as_ref().is_some_and(Vec::is_empty) {
            tzspec = None;
        }
        let (rule_stdoff, rule_dstoff) = if num_transitions == 0 {
            let off = types.first()?.offset;
            (off, Some(off))
        } else {
            let mut stdoff = 0;
            for &t in type_idxs.iter().rev() {
                if !types[t].isdst {
                    stdoff = types[t].offset;
                    break;
                }
            }
            (stdoff, None)
        };
        return Some(TzFile {
            transitions,
            type_idxs,
            types,
            zone_names,
            leaps,
            tzspec,
            rule_stdoff,
            rule_dstoff,
        });
    }
}

/// The scanf conversion `%hu`: white space, an optional sign, digits (`strtoul`,
/// saturating at `ULONG_MAX`, negated modulo 2**64), truncated to `unsigned short`.
/// Returns the value and the bytes consumed, `None` if no digit follows.
fn scan_hu(s: &[u8]) -> Option<(u16, usize)> {
    let mut i = 0;
    while i < s.len() && matches!(s[i], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        i += 1;
    }
    let mut negative = false;
    if i < s.len() && (s[i] == b'+' || s[i] == b'-') {
        negative = s[i] == b'-';
        i += 1;
    }
    let start = i;
    let mut value: u64 = 0;
    let mut overflow = false;
    while i < s.len() && s[i].is_ascii_digit() {
        match value
            .checked_mul(10)
            .and_then(|v| v.checked_add(u64::from(s[i] - b'0')))
        {
            Some(v) => value = v,
            None => overflow = true,
        }
        i += 1;
    }
    if i == start {
        return None;
    }
    if overflow {
        value = u64::MAX;
    } else if negative {
        value = value.wrapping_neg();
    }
    Some((value as u16, i))
}

/// `sscanf (tz, "%hu%n:%hu%n:%hu%n", &hh, &consumed, &mm, &consumed, &ss, &consumed)`:
/// the number of conversions and the bytes consumed by the last successful one.
fn scan_hms(s: &[u8], hms: &mut [u16; 3]) -> (usize, usize) {
    let mut pos = 0;
    let mut consumed = 0;
    for (k, slot) in hms.iter_mut().enumerate() {
        if k > 0 {
            if s.get(pos) != Some(&b':') {
                return (k, consumed);
            }
            pos += 1;
        }
        match scan_hu(&s[pos..]) {
            Some((v, n)) => {
                *slot = v;
                pos += n;
                consumed = pos;
            }
            None => return (k, consumed),
        }
    }
    (3, consumed)
}

fn compute_offset(ss: u16, mm: u16, hh: u16) -> i64 {
    i64::from(ss.min(59)) + i64::from(mm.min(59)) * 60 + i64::from(hh.min(24)) * 3600
}

/// What `__tzset_parse_tz` leaves: rules, or the posixrules file it switched to.
enum Parsed {
    Rules([Rule; 2]),
    File(TzFile),
}

struct TzParser<'a> {
    source: &'a CSource,
    rule_dstoff: i64,
}

impl TzParser<'_> {
    fn parse_tzname(tz: &[u8], p: &mut usize, rule: &mut Rule) -> bool {
        let start = *p;
        let mut q = start;
        while q < tz.len() && tz[q].is_ascii_alphabetic() {
            q += 1;
        }
        let (name_start, len);
        if q - start < 3 {
            q = *p;
            if tz.get(q) != Some(&b'<') {
                return false;
            }
            q += 1;
            name_start = q;
            while q < tz.len() && (tz[q].is_ascii_alphanumeric() || tz[q] == b'+' || tz[q] == b'-')
            {
                q += 1;
            }
            len = q - name_start;
            let close = tz.get(q) == Some(&b'>');
            q += 1;
            if !close || len < 3 {
                return false;
            }
        } else {
            name_start = start;
            len = q - start;
        }
        rule.name = tz[name_start..name_start + len].to_vec();
        *p = q;
        true
    }

    fn parse_offset(tz: &[u8], p: &mut usize, rules: &mut [Rule; 2], which: usize) -> bool {
        let mut i = *p;
        let c = tz.get(i).copied().unwrap_or(0);
        if which == 0 && (c == 0 || (c != b'+' && c != b'-' && !c.is_ascii_digit())) {
            return false;
        }
        let sign: i64 = if c == b'-' || c == b'+' {
            i += 1;
            if c == b'-' { 1 } else { -1 }
        } else {
            -1
        };
        *p = i;
        let mut hms = [0u16; 3];
        let (n, consumed) = scan_hms(&tz[i..], &mut hms);
        if n > 0 {
            rules[which].offset = sign * compute_offset(hms[2], hms[1], hms[0]);
        } else if which == 0 {
            rules[0].offset = 0;
            return false;
        } else {
            rules[1].offset = rules[0].offset + 3600;
        }
        *p = i + consumed;
        true
    }

    fn parse_rule(tz: &[u8], p: &mut usize, rule: &mut Rule, which: usize) -> bool {
        let mut i = *p;
        if tz.get(i) == Some(&b',') {
            i += 1;
        }
        let c = tz.get(i).copied().unwrap_or(0);
        if c == b'J' || c.is_ascii_digit() {
            rule.rtype = if c == b'J' {
                RuleType::J1
            } else {
                RuleType::J0
            };
            if rule.rtype == RuleType::J1 {
                i += 1;
                if !tz.get(i).is_some_and(u8::is_ascii_digit) {
                    return false;
                }
            }
            let start = i;
            let mut d: u64 = 0;
            while i < tz.len() && tz[i].is_ascii_digit() {
                d = d.saturating_mul(10).saturating_add(u64::from(tz[i] - b'0'));
                i += 1;
            }
            if i == start || d > 365 {
                return false;
            }
            if rule.rtype == RuleType::J1 && d == 0 {
                return false;
            }
            rule.d = d as u16;
        } else if c == b'M' {
            rule.rtype = RuleType::M;
            // sscanf (tz, "M%hu.%hu.%hu%n", ...) != 3
            let mut q = i + 1;
            let mut vals = [0u16; 3];
            let mut ok = true;
            for (k, v) in vals.iter_mut().enumerate() {
                if k > 0 {
                    if tz.get(q) != Some(&b'.') {
                        ok = false;
                        break;
                    }
                    q += 1;
                }
                match scan_hu(&tz[q.min(tz.len())..]) {
                    Some((x, n)) => {
                        *v = x;
                        q += n;
                    }
                    None => {
                        ok = false;
                        break;
                    }
                }
            }
            // The fields scanned before a failure are stored all the same.
            rule.m = vals[0];
            rule.n = vals[1];
            rule.d = vals[2];
            if !ok || rule.m < 1 || rule.m > 12 || rule.n < 1 || rule.n > 5 || rule.d > 6 {
                return false;
            }
            i = q;
        } else if c == 0 {
            rule.rtype = RuleType::M;
            if which == 0 {
                (rule.m, rule.n, rule.d) = (3, 2, 0);
            } else {
                (rule.m, rule.n, rule.d) = (11, 1, 0);
            }
        } else {
            return false;
        }
        let c = tz.get(i).copied().unwrap_or(0);
        if c != 0 && c != b'/' && c != b',' {
            return false;
        } else if c == b'/' {
            i += 1;
            if i >= tz.len() {
                return false;
            }
            let negative = tz[i] == b'-';
            i += usize::from(negative);
            let mut hms = [2u16, 0, 0];
            let (_, consumed) = scan_hms(&tz[i..], &mut hms);
            i += consumed;
            let secs = i64::from(hms[0]) * 3600 + i64::from(hms[1]) * 60 + i64::from(hms[2]);
            rule.secs = if negative { -secs } else { secs };
        } else {
            rule.secs = 2 * 3600;
        }
        rule.computed_for = -1;
        *p = i;
        true
    }

    /// `__tzset_parse_tz`. `default`: a DST name without a rule may load `posixrules`
    /// (from `tzset`); else (a TZif footer, parsed inside `localtime`) that case is
    /// refused: glibc would replace the loaded file in the middle of the conversion,
    /// and zic never writes such a footer.
    fn parse_tz(&self, tz: &[u8], default: bool) -> PyResult<Parsed> {
        let mut rules = [Rule::zeroed(b""), Rule::zeroed(b"")];
        let mut p = 0;
        if Self::parse_tzname(tz, &mut p, &mut rules[0])
            && Self::parse_offset(tz, &mut p, &mut rules, 0)
        {
            if p < tz.len() {
                if Self::parse_tzname(tz, &mut p, &mut rules[1]) {
                    Self::parse_offset(tz, &mut p, &mut rules, 1);
                    let rest = &tz[p..];
                    if rest.is_empty() || rest == b"," {
                        if !default {
                            return Err(PyError::new(
                                Kind::NotImplementedError,
                                "a TZif footer with a DST name and no rule",
                            ));
                        }
                        if let Some(file) = self.tzfile_default(&rules)? {
                            return Ok(Parsed::File(file));
                        }
                    }
                }
                let [a, b] = &mut rules;
                if Self::parse_rule(tz, &mut p, a, 0) {
                    Self::parse_rule(tz, &mut p, b, 1);
                }
            } else {
                rules[1].name = rules[0].name.clone();
                rules[1].offset = rules[0].offset;
            }
        }
        Ok(Parsed::Rules(rules))
    }

    /// `__tzfile_default`: `posixrules` with the user's names and offsets.
    fn tzfile_default(&self, rules: &[Rule; 2]) -> PyResult<Option<TzFile>> {
        let Some(mut file) = read_file(self.source, TZDEFRULES)? else {
            return Ok(None);
        };
        if file.types.len() < 2 {
            return Ok(None);
        }
        let (stdoff, dstoff) = (rules[0].offset, rules[1].offset);
        let rule_dstoff = file.rule_dstoff.unwrap_or(self.rule_dstoff);
        let mut isdst = false;
        for i in 0..file.transitions.len() {
            let tt = file.types[file.type_idxs[i]].clone();
            file.type_idxs[i] = usize::from(tt.isdst);
            if tt.isgmt {
            } else if isdst && !tt.isstd {
                file.transitions[i] = file.transitions[i].wrapping_add(dstoff - rule_dstoff);
            } else {
                file.transitions[i] = file.transitions[i].wrapping_add(stdoff - file.rule_stdoff);
            }
            isdst = tt.isdst;
        }
        file.rule_stdoff = stdoff;
        file.rule_dstoff = Some(dstoff);
        let mut names = rules[0].name.clone();
        names.push(0);
        let dst_idx = names.len();
        names.extend_from_slice(&rules[1].name);
        names.push(0);
        file.zone_names = names;
        file.types.truncate(2);
        file.types[0].idx = 0;
        file.types[0].offset = stdoff;
        file.types[0].isdst = false;
        file.types[1].idx = dst_idx;
        file.types[1].offset = dstoff;
        file.types[1].isdst = true;
        Ok(Some(file))
    }
}

/// Reads and parses a TZif file as `__tzfile_read` names it.
fn read_file(source: &CSource, name: &str) -> PyResult<Option<TzFile>> {
    if name.is_empty() {
        return Ok(None);
    }
    let bytes: Option<Vec<u8>> = if name.starts_with('/') {
        std::fs::read(name).ok()
    } else {
        match source {
            CSource::System(tzdir) => {
                let dir = tzdir
                    .as_deref()
                    .filter(|d| !d.is_empty())
                    .unwrap_or(DEFAULT_TZDIR);
                std::fs::read(format!("{dir}/{name}")).ok()
            }
            CSource::Bundled => bundled_path(name)?.map(<[u8]>::to_vec),
        }
    };
    Ok(bytes.and_then(|b| parse_tzfile(&b)))
}

/// `fopen (TZDIR "/" name)` with `TZDIR` the `zoneinfo` folder of the `tzdata` package:
/// the TZif file the kernel resolves `name` to, component by component (`.`, empty
/// components, `..`), or `None` where the open or the read fails (a missing component,
/// a component below a file, a trailing slash after a file, a folder, a file that is
/// not TZif). The package folder above `zoneinfo` holds no TZif file but `zoneinfo`.
///
/// # Errors
///
/// `NotImplementedError` for a name that leaves the package folder: what glibc reads
/// there depends on the installation.
fn bundled_path(name: &str) -> PyResult<Option<&'static [u8]>> {
    let is_dir = |dir: &str| {
        dir.is_empty()
            || crate::tzdb::bundled_keys().any(|k| {
                k.strip_prefix(dir)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
    };
    // `None`: the package folder above `zoneinfo`.
    let mut dir: Option<Vec<&str>> = Some(Vec::new());
    let mut file = None;
    for comp in name.split('/') {
        if file.is_some() {
            return Ok(None);
        }
        match (comp, &mut dir) {
            ("" | ".", _) => {}
            ("..", Some(parts)) => {
                if parts.pop().is_none() {
                    dir = None;
                }
            }
            ("..", None) => {
                return Err(PyError::new(
                    Kind::NotImplementedError,
                    format!("TZ={name} names a file outside the tzdata package"),
                ));
            }
            ("zoneinfo", None) => dir = Some(Vec::new()),
            (_, None) => return Ok(None),
            (_, Some(parts)) => {
                let path = if parts.is_empty() {
                    comp.to_owned()
                } else {
                    format!("{}/{comp}", parts.join("/"))
                };
                if let Some(bytes) = crate::tzdb::bundled_tzif(&path) {
                    file = Some(bytes);
                } else if is_dir(&path) {
                    parts.push(comp);
                } else {
                    return Ok(None);
                }
            }
        }
    }
    Ok(file)
}

/// `__offtime (t, offset, tp)`: `None` where glibc fails with `EOVERFLOW`.
fn offtime(t: i64, offset: i64) -> Option<Tm> {
    let mut days = t / SECS_PER_DAY;
    let mut rem = t % SECS_PER_DAY + offset;
    while rem < 0 {
        rem += SECS_PER_DAY;
        days -= 1;
    }
    while rem >= SECS_PER_DAY {
        rem -= SECS_PER_DAY;
        days += 1;
    }
    let hour = (rem / 3600) as u32;
    rem %= 3600;
    let minute = (rem / 60) as u32;
    let second = (rem % 60) as u32;
    let wday = crate::pyint::modulo(4 + days, 7) as u32;
    let div = |a: i64, b: i64| a / b - i64::from(a % b < 0);
    let leaps_thru = |y: i64| div(y, 4) - div(y, 100) + div(y, 400);
    let mut y: i64 = 1970;
    while days < 0 || days >= if is_leap(y) { 366 } else { 365 } {
        let yg = y + days / 365 - i64::from(days % 365 < 0);
        days -= (yg - y) * 365 + leaps_thru(yg - 1) - leaps_thru(y - 1);
        y = yg;
    }
    let tm_year = i32::try_from(y - 1900).ok()?;
    let ip = &MON_YDAY[usize::from(is_leap(y))];
    let mut m = 11;
    while days < ip[m] {
        m -= 1;
    }
    Some(Tm {
        year: tm_year.wrapping_add(1900),
        month: m as u32 + 1,
        day: (days - ip[m]) as u32 + 1,
        hour,
        minute,
        second,
        wday,
        yday: days as u32,
        isdst: false,
        gmtoff: 0,
        zone: b"GMT".to_vec(),
    })
}

/// `__mon_yday[leap][index]` as glibc reads it with an index of the rule's month: the
/// two rows lie one after the other, so an index past a row reads the next one
/// (`M0` in a leap year reads 365, `M14` in another year 0). Outside both rows glibc
/// reads whatever precedes or follows the table in its library, which its source does
/// not define (in the measured build of glibc 2.43 the halfword 0 before it and 21696
/// after it, both from other data): the port raises there.
fn month_yday(leap: bool, index: i32, rule_m: u16, year: i32) -> PyResult<i64> {
    let flat = 13 * i32::from(leap) + index;
    usize::try_from(flat)
        .ok()
        .and_then(|f| MON_YDAY.as_flattened().get(f).copied())
        .ok_or_else(|| {
            PyError::new(
                Kind::NotImplementedError,
                format!(
                    "the TZ rule of month {rule_m} in the year {year}: glibc reads outside its table of month starts"
                ),
            )
        })
}

/// `compute_change (rule, year)`.
///
/// # Errors
///
/// `NotImplementedError` where a month rule out of range (stored by a `parse_rule` that
/// failed) makes glibc read outside `__mon_yday`, see [`month_yday`].
fn compute_change(rule: &mut Rule, year: i32) -> PyResult<()> {
    if year != -1 && rule.computed_for == year {
        return Ok(());
    }
    let mut t: i64 = if year > 1970 {
        // C `int` arithmetic, then the multiplication by `(__time64_t) 86400`.
        let days = (year - 1970)
            .wrapping_mul(365)
            .wrapping_add((year - 1) / 4 - 1970 / 4)
            .wrapping_sub((year - 1) / 100 - 1970 / 100)
            .wrapping_add((year - 1) / 400 - 1970 / 400);
        i64::from(days) * SECS_PER_DAY
    } else {
        0
    };
    let leap = is_leap(i64::from(year));
    match rule.rtype {
        RuleType::J1 => {
            t += (i64::from(rule.d) - 1) * SECS_PER_DAY;
            if rule.d >= 60 && leap {
                t += SECS_PER_DAY;
            }
        }
        RuleType::J0 => t += i64::from(rule.d) * SECS_PER_DAY,
        RuleType::M => {
            let m = i32::from(rule.m);
            let myday = |k: i32| month_yday(leap, k, rule.m, year);
            t += myday(m - 1)? * SECS_PER_DAY;
            let m1 = (m + 9) % 12 + 1;
            // `year - 1` wraps at INT_MIN, as the measured glibc does.
            let yy0 = if rule.m <= 2 {
                year.wrapping_sub(1)
            } else {
                year
            };
            let yy1 = yy0 / 100;
            let yy2 = yy0 % 100;
            let mut dow = ((26 * m1 - 2) / 10 + 1 + yy2 + yy2 / 4 + yy1 / 4 - 2 * yy1) % 7;
            if dow < 0 {
                dow += 7;
            }
            let mut d = i32::from(rule.d) - dow;
            if d < 0 {
                d += 7;
            }
            for _ in 1..rule.n {
                if i64::from(d + 7) >= myday(m)? - myday(m - 1)? {
                    break;
                }
                d += 7;
            }
            t += i64::from(d) * SECS_PER_DAY;
        }
    }
    rule.change = t - rule.offset + rule.secs;
    rule.computed_for = year;
    Ok(())
}

/// `__tz_compute (timer, tm, 1)`: DST flag, zone name and offset of the rules.
fn tz_compute(rules: &mut [Rule; 2], timer: i64, utc_year: i32) -> PyResult<(bool, Vec<u8>, i64)> {
    compute_change(&mut rules[0], utc_year)?;
    compute_change(&mut rules[1], utc_year)?;
    let isdst = if rules[0].change > rules[1].change {
        timer < rules[1].change || timer >= rules[0].change
    } else {
        timer >= rules[0].change && timer < rules[1].change
    };
    let r = &rules[usize::from(isdst)];
    Ok((isdst, r.name.clone(), r.offset))
}

fn eoverflow() -> PyError {
    PyError::new(
        Kind::OsError,
        "[Errno 75] Value too large for defined data type",
    )
}

impl CZone {
    /// `tzset_internal` in a fresh process for `TZ` (`None`: unset).
    ///
    /// # Errors
    ///
    /// `NotImplementedError` for a `TZ` path outside the bundled package.
    pub fn load(tz: Option<&str>, source: &CSource) -> PyResult<CZone> {
        // getenv ends at a NUL.
        let tz = tz.map(|t| t.split('\0').next().unwrap_or(""));
        let mut tz = tz.map(|t| if t.is_empty() { "Universal" } else { t });
        if let Some(t) = tz {
            tz = Some(t.strip_prefix(':').unwrap_or(t));
        }
        let name = tz.unwrap_or(TZDEFAULT);
        let utc = || [Rule::zeroed(b"UTC"), Rule::zeroed(b"UTC")];
        // `rule_dstoff` is a static of tzfile.c, 0 in a fresh process.
        if let Some(file) = read_file(source, name)? {
            return Ok(CZone {
                file: Some(file),
                rules: utc(),
            });
        }
        if tz.is_none() || name.is_empty() || name == TZDEFAULT {
            let mut rules = utc();
            rules[0].change = -1;
            rules[1].change = -1;
            return Ok(CZone { file: None, rules });
        }
        let parser = TzParser {
            source,
            rule_dstoff: 0,
        };
        Ok(match parser.parse_tz(name.as_bytes(), true)? {
            Parsed::Rules(rules) => CZone { file: None, rules },
            Parsed::File(file) => CZone {
                file: Some(file),
                rules: utc(),
            },
        })
    }

    /// `localtime_r(&t, &tm)`.
    ///
    /// # Errors
    ///
    /// `OSError: [Errno 75] Value too large for defined data type` where the year does
    /// not fit a C `int`, as CPython's `_PyTime_localtime` reports it.
    pub fn localtime(&self, t: i64) -> PyResult<Tm> {
        let (isdst, zone, gmtoff, leap_correction, leap_extra) = match &self.file {
            None => {
                let utc = offtime(t, 0).ok_or_else(eoverflow)?;
                let mut rules = self.rules.clone();
                let (isdst, zone, off) = tz_compute(&mut rules, t, utc.year)?;
                (isdst, zone, off, 0, 0)
            }
            Some(f) => {
                let (isdst, zone, off) = self.tzfile_compute(f, t)?;
                let (corr, hit) = leap(f, t);
                (isdst, zone, off, corr, hit)
            }
        };
        let mut tm = offtime(t, gmtoff - leap_correction).ok_or_else(eoverflow)?;
        tm.second += leap_extra;
        tm.isdst = isdst;
        tm.zone = zone;
        tm.gmtoff = gmtoff;
        Ok(tm)
    }

    fn tzfile_compute(&self, f: &TzFile, timer: i64) -> PyResult<(bool, Vec<u8>, i64)> {
        let n = f.transitions.len();
        let info_of = |ty: &TType| -> PyResult<(bool, Vec<u8>, i64)> {
            Ok((ty.isdst, f.name(ty.idx)?, ty.offset))
        };
        if n == 0 || timer < f.transitions[0] {
            let mut i = 0;
            while i < f.types.len() && f.types[i].isdst {
                i += 1;
            }
            if i == f.types.len() {
                i = 0;
            }
            return info_of(&f.types[i]);
        }
        let use_last = || info_of(&f.types[f.type_idxs[n - 1]]);
        if timer >= f.transitions[n - 1] {
            let Some(spec) = &f.tzspec else {
                return use_last();
            };
            let parser = TzParser {
                source: &CSource::Bundled,
                rule_dstoff: 0,
            };
            let Parsed::Rules(mut rules) = parser.parse_tz(spec, false)? else {
                return use_last();
            };
            let Some(utc) = offtime(timer, 0) else {
                return use_last();
            };
            return tz_compute(&mut rules, timer, utc.year);
        }
        // The search of __tzfile_compute, guess first.
        let t = &f.transitions;
        let (mut lo, mut hi) = (0usize, n - 1);
        let guess = (i128::from(t[n - 1]) - i128::from(timer)) / 15_778_476;
        let mut found = None;
        if let Ok(g) = usize::try_from(guess)
            && g < n
        {
            let mut i = n - 1 - g;
            let out_of_order = || {
                PyError::new(
                    Kind::NotImplementedError,
                    "a TZif file with transitions out of order",
                )
            };
            if timer < t[i] {
                if i < 10 || timer >= t[i - 10] {
                    while timer < t[i - 1] {
                        i -= 1;
                        if i == 0 {
                            return Err(out_of_order());
                        }
                    }
                    found = Some(i);
                } else {
                    hi = i - 10;
                }
            } else if i + 10 >= n || timer < t[i + 10] {
                while timer >= t[i] {
                    i += 1;
                    if i == n {
                        return Err(out_of_order());
                    }
                }
                found = Some(i);
            } else {
                lo = i + 10;
            }
        }
        let i = match found {
            Some(i) => i,
            None => {
                while lo + 1 < hi {
                    let i = (lo + hi) / 2;
                    if timer < t[i] {
                        hi = i;
                    } else {
                        lo = i;
                    }
                }
                hi
            }
        };
        info_of(&f.types[f.type_idxs[i - 1]])
    }

    /// The values `init_timezone` gives the `time` module at import, `now` the clock
    /// in seconds then: `(tzname, timezone, altzone, daylight)`.
    ///
    /// # Errors
    ///
    /// `RuntimeError: invalid GMT offset` beyond 48 hours, the errors of [`Self::localtime`].
    pub fn time_module(&self, now: i64) -> PyResult<TimeModule> {
        const YEAR: i64 = (365 * 24 + 6) * 3600;
        // C division: truncation toward zero, as Rust's.
        let t = now / YEAR * YEAR;
        let jan = self.localtime(t)?;
        let jul = self.localtime(t + YEAR / 2)?;
        let name = |tm: &Tm| -> PyResult<String> {
            let cut = &tm.zone[..tm.zone.len().min(9)];
            String::from_utf8(cut.to_vec()).map_err(|_| {
                PyError::new(
                    Kind::NotImplementedError,
                    "a zone abbreviation that is not UTF-8",
                )
            })
        };
        let (janzone, julyzone) = (-jan.gmtoff, -jul.gmtoff);
        const MAX_TIMEZONE: i64 = 48 * 3600;
        if [janzone, julyzone]
            .iter()
            .any(|z| !(-MAX_TIMEZONE..=MAX_TIMEZONE).contains(z))
        {
            return Err(PyError::new(Kind::RuntimeError, "invalid GMT offset"));
        }
        let (janname, julyname) = (name(&jan)?, name(&jul)?);
        Ok(if janzone < julyzone {
            TimeModule {
                tzname: (julyname, janname),
                timezone: julyzone,
                altzone: janzone,
                daylight: janzone != julyzone,
            }
        } else {
            TimeModule {
                tzname: (janname, julyname),
                timezone: janzone,
                altzone: julyzone,
                daylight: janzone != julyzone,
            }
        })
    }
}

/// The leap second correction of `__tzfile_compute`: `(leap_correct, leap_hit)`.
fn leap(f: &TzFile, timer: i64) -> (i64, u32) {
    let mut i = f.leaps.len();
    loop {
        if i == 0 {
            return (0, 0);
        }
        i -= 1;
        if timer >= f.leaps[i].0 {
            break;
        }
    }
    let correct = f.leaps[i].1;
    let mut hit = 0;
    let prev = if i == 0 { 0 } else { f.leaps[i - 1].1 };
    if timer == f.leaps[i].0 && f.leaps[i].1 > prev {
        hit = 1;
        while i > 0 && f.leaps[i].0 == f.leaps[i - 1].0 + 1 && f.leaps[i].1 == f.leaps[i - 1].1 + 1
        {
            hit += 1;
            i -= 1;
        }
    }
    (correct, hit)
}

/// `time.tzname`, `time.timezone`, `time.altzone`, `time.daylight`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeModule {
    /// `time.tzname`.
    pub tzname: (String, String),
    /// `time.timezone`: seconds west of UTC of standard time.
    pub timezone: i64,
    /// `time.altzone`.
    pub altzone: i64,
    /// `time.daylight`.
    pub daylight: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn zone(tz: &str) -> CZone {
        CZone::load(Some(tz), &CSource::System(None)).unwrap()
    }

    #[test]
    fn posix_strings() {
        // Values of CPython 3.13 on glibc 2.43 (time.localtime, time.tzname).
        let tm = zone("UTC+3").localtime(0).unwrap();
        assert_eq!(
            (tm.gmtoff, tm.zone.as_slice(), tm.hour),
            (-10800, &b"UTC"[..], 21)
        );
        assert_eq!(zone("garbage").localtime(0).unwrap().zone, b"garbage");
        assert_eq!(zone("AB+3").localtime(0).unwrap().zone, b"");
        assert_eq!(zone("<+03>-3").localtime(0).unwrap().gmtoff, 10800);
        assert_eq!(zone("UTC+99").localtime(0).unwrap().gmtoff, -86400);
        assert_eq!(zone("UTC+3:30:15").localtime(0).unwrap().gmtoff, -12615);
        let m = zone("CET-1CEST,M3.5.0,M10.5.0/3")
            .time_module(1_718_446_830)
            .unwrap();
        assert_eq!(m.tzname, ("CET".to_owned(), "CEST".to_owned()));
        assert_eq!((m.timezone, m.altzone, m.daylight), (-3600, -7200, true));
    }

    #[test]
    fn overflow() {
        let z = zone("UTC");
        assert_eq!(z.localtime(i64::MIN).unwrap_err().kind, Kind::OsError);
        assert_eq!(z.localtime(-62_135_596_800).unwrap().year, 1);
    }

    /// `(year, month, day, hour, minute, second, isdst, gmtoff, zone)` of `localtime`.
    fn local(tz: &str, t: i64) -> (i32, u32, u32, u32, u32, u32, bool, i64, String) {
        let tm = zone(tz).localtime(t).unwrap();
        let zone = String::from_utf8(tm.zone).unwrap();
        let (y, mo, d, h, mi, s) = (tm.year, tm.month, tm.day, tm.hour, tm.minute, tm.second);
        (y, mo, d, h, mi, s, tm.isdst, tm.gmtoff, zone)
    }

    #[test]
    fn rules_out_of_range() {
        // CPython 3.13 on glibc 2.43, a fresh process per TZ. A month rule out of range
        // makes parse_rule fail after it stored the month; glibc then uses it.
        let abc = |y, mo, d, h, mi, s| (y, mo, d, h, mi, s, false, -3600, "ABC".to_owned());
        let def = |y, mo, d, h, mi, s| (y, mo, d, h, mi, s, true, 0, "DEF".to_owned());
        // M0 in a leap year reads __mon_yday[0][12].
        let m0 = "ABC1DEF,M0.1.0,M10.1.0";
        assert_eq!(local(m0, 1_735_689_599), abc(2024, 12, 31, 22, 59, 59));
        // M14 in another year reads __mon_yday[1][0].
        let m14 = "ABC1DEF,M14.1.0,M10.1.0";
        assert_eq!(local(m14, 1_672_793_999), abc(2023, 1, 3, 23, 59, 59));
        assert_eq!(local(m14, 1_672_794_000), def(2023, 1, 4, 1, 0, 0));
        // A rule cut off after ",M" keeps the month 0.
        let cut = "ABC1DEF,M3.2.0,M";
        assert_eq!(local(cut, 1_710_039_599), abc(2024, 3, 10, 1, 59, 59));
        assert_eq!(local(cut, 1_710_039_600), def(2024, 3, 10, 3, 0, 0));
        assert_eq!(local(cut, 1_735_689_599), def(2024, 12, 31, 23, 59, 59));
        // Outside both rows glibc reads memory its source does not define.
        for (tz, t) in [
            (m0, 1_672_793_999),
            (m14, 1_704_067_200),
            (cut, 1_672_531_200),
        ] {
            let err = zone(tz).localtime(t).unwrap_err();
            assert_eq!(err.kind, Kind::NotImplementedError, "{tz}");
        }
        let err = zone("ABC1DEF,M65535.1.0,M10.1.0").localtime(0).unwrap_err();
        assert_eq!(err.kind, Kind::NotImplementedError);
    }

    #[test]
    fn wrapped_year() {
        // time.localtime(67767976233532800): the UTC year wraps to INT_MIN, and the rule
        // of February computes `year - 1` from it.
        assert_eq!(
            local("ABC1DEF,M3.1.0,M2.1.0", 67_767_976_233_532_800),
            (-2_147_483_648, 1, 1, 0, 0, 0, true, 0, "DEF".to_owned())
        );
        assert_eq!(
            local("ABC1DEF,M1.1.0,M2.1.0", 67_767_976_233_532_800),
            (
                2_147_483_647,
                12,
                31,
                23,
                0,
                0,
                false,
                -3600,
                "ABC".to_owned()
            )
        );
    }

    #[test]
    fn negative_rule_time() {
        // "/-2": the change two hours before midnight, at 22:00 UTC on 9 March 2024.
        let tz = "AAA0BBB,M3.2.0/-2,M11.1.0/2";
        assert_eq!(
            local(tz, 1_710_021_599),
            (2024, 3, 9, 21, 59, 59, false, 0, "AAA".to_owned())
        );
        assert_eq!(
            local(tz, 1_710_021_600),
            (2024, 3, 9, 23, 0, 0, true, 3600, "BBB".to_owned())
        );
    }

    #[test]
    fn bundled_relative_names() {
        // CPython 3.13 on glibc 2.43 with TZDIR the zoneinfo folder of tzdata.
        let name = |tz: &str| {
            let z = CZone::load(Some(tz), &CSource::Bundled).unwrap();
            String::from_utf8(z.localtime(0).unwrap().zone).unwrap()
        };
        for tz in [
            "./Europe/Berlin",
            "Europe//Berlin",
            "Europe/../Europe/Berlin",
            "../zoneinfo/Europe/Berlin",
        ] {
            assert_eq!(name(tz), "CET", "{tz}");
        }
        // The open fails, the name is parsed as POSIX rules.
        for (tz, zone) in [
            ("Europe/Berlin/", "Europe"),
            ("Europe/Berlin/.", "Europe"),
            ("Foo/../Europe/Berlin", "Foo"),
            ("../zones", ""),
            ("zoneinfo/Europe/Berlin", "zoneinfo"),
        ] {
            assert_eq!(name(tz), zone, "{tz}");
        }
        let err = CZone::load(Some("../../tzdata/zoneinfo/UTC"), &CSource::Bundled).unwrap_err();
        assert_eq!(err.kind, Kind::NotImplementedError);
    }

    #[test]
    fn scanf() {
        assert_eq!(scan_hu(b" 12x"), Some((12, 3)));
        assert_eq!(scan_hu(b"-1"), Some((65535, 2)));
        assert_eq!(scan_hu(b"99999999999999999999999"), Some((65535, 23)));
        assert_eq!(scan_hu(b"x"), None);
    }
}
