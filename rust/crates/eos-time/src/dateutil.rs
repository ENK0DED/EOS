//! The date-time parser of python-dateutil 2.9.0 (`dateutil/parser/_parser.py`), as
//! pendulum's non-strict parsing calls it: `parse(text, dayfirst=False, yearfirst=True)`
//! with the default `parserinfo` (English names) and no `tzinfos`.
//!
//! The numbers of the reference are Python `int` and `decimal.Decimal`. Here they are
//! `i128` (saturating: digit strings beyond 38 digits are clamped) and [`Dec`], the
//! exact decimal of a token of digits.

use std::cmp::Ordering;

use crate::datetime::{Naive, naive_now};
use crate::error::{Kind, PyError, PyResult};
use crate::pystr;
use crate::timedelta::TimeDelta;

/// The time zone `_build_tzaware` attaches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedTz {
    /// `tz.UTC` or `tz.tzlocal()` of a zone without DST named `UTC` (`tzname(None)` is
    /// `"UTC"` for both).
    Utc,
    /// `tz.tzoffset(name, seconds)`.
    Offset(Option<String>, i64),
}

/// `parse()` result: naive fields and the time zone.
#[derive(Clone, Debug)]
pub struct Parsed {
    /// Fields.
    pub naive: Naive,
    /// Time zone, None: naive.
    pub tz: Option<ParsedTz>,
}

/// `_timelex.split(s)`.
pub fn split(s: &str) -> Vec<String> {
    let chars: Vec<char> = s.chars().filter(|&c| c != '\0').collect();
    let mut pos = 0;
    let mut charstack: Vec<char> = Vec::new();
    let mut tokenstack: Vec<String> = Vec::new();
    let mut out = Vec::new();
    let mut eof = false;
    loop {
        if !tokenstack.is_empty() {
            out.push(tokenstack.remove(0));
            continue;
        }
        let mut seenletters = false;
        let mut token: Option<String> = None;
        let mut state: Option<&str> = None;
        while !eof {
            let next = if charstack.is_empty() {
                let c = chars.get(pos).copied();
                pos += 1;
                c
            } else {
                Some(charstack.remove(0))
            };
            let Some(c) = next else {
                eof = true;
                break;
            };
            let tok = token.get_or_insert_with(String::new);
            match state {
                None => {
                    tok.push(c);
                    if pystr::is_alpha(c) {
                        state = Some("a");
                    } else if pystr::is_digit(c) {
                        state = Some("0");
                    } else if pystr::is_space(c) {
                        *tok = " ".to_owned();
                        break;
                    } else {
                        break;
                    }
                }
                Some("a") => {
                    seenletters = true;
                    if pystr::is_alpha(c) {
                        tok.push(c);
                    } else if c == '.' {
                        tok.push(c);
                        state = Some("a.");
                    } else {
                        charstack.push(c);
                        break;
                    }
                }
                Some("0") => {
                    if pystr::is_digit(c) {
                        tok.push(c);
                    } else if c == '.' || (c == ',' && pystr::len(tok) >= 2) {
                        tok.push(c);
                        state = Some("0.");
                    } else {
                        charstack.push(c);
                        break;
                    }
                }
                Some("a.") => {
                    seenletters = true;
                    if c == '.' || pystr::is_alpha(c) {
                        tok.push(c);
                    } else if pystr::is_digit(c) && tok.ends_with('.') {
                        tok.push(c);
                        state = Some("0.");
                    } else {
                        charstack.push(c);
                        break;
                    }
                }
                _ => {
                    // "0."
                    if c == '.' || pystr::is_digit(c) {
                        tok.push(c);
                    } else if pystr::is_alpha(c) && tok.ends_with('.') {
                        tok.push(c);
                        state = Some("a.");
                    } else {
                        charstack.push(c);
                        break;
                    }
                }
            }
        }
        let Some(mut tok) = token else {
            break;
        };
        if matches!(state, Some("a.") | Some("0."))
            && (seenletters
                || tok.matches('.').count() > 1
                || tok.ends_with('.')
                || tok.ends_with(','))
        {
            // `re.split("([.,])", token)`: pieces and separators; empty pieces dropped
            // after the first.
            let mut pieces: Vec<String> = Vec::new();
            let mut cur = String::new();
            for c in tok.chars() {
                if c == '.' || c == ',' {
                    pieces.push(std::mem::take(&mut cur));
                    pieces.push(c.to_string());
                } else {
                    cur.push(c);
                }
            }
            pieces.push(cur);
            tok = pieces[0].clone();
            for p in pieces.into_iter().skip(1) {
                if !p.is_empty() {
                    tokenstack.push(p);
                }
            }
        }
        if state == Some("0.") && !tok.contains('.') {
            tok = tok.replace(',', ".");
        }
        out.push(tok);
    }
    out
}

/// A `decimal.Decimal` of a numeric token: `int` digits, then fraction digits.
#[derive(Clone, Debug)]
pub struct Dec {
    int: i128,
    frac: Vec<u32>,
}

impl Dec {
    /// `_to_decimal(val)`: digits with at most one point.
    fn parse(s: &str) -> PyResult<Dec> {
        let error = || PyError::value(format!("Could not convert {s} to decimal"));
        let (a, b) = match s.split_once('.') {
            Some((a, b)) => (a, Some(b)),
            None => (s, None),
        };
        let digits =
            |t: &str| -> Option<Vec<u32>> { t.chars().map(pystr::decimal_value).collect() };
        let ia = digits(a).ok_or_else(error)?;
        let fb = match b {
            Some(b) => digits(b).ok_or_else(error)?,
            None => Vec::new(),
        };
        if ia.is_empty() && fb.is_empty() {
            return Err(error());
        }
        let mut int: i128 = 0;
        for d in ia {
            int = int.saturating_mul(10).saturating_add(i128::from(d));
        }
        Ok(Dec { int, frac: fb })
    }

    fn frac_nonzero(&self) -> bool {
        self.frac.iter().any(|&d| d != 0)
    }

    /// `int(value)`.
    fn trunc(&self) -> i128 {
        self.int
    }

    fn cmp_int(&self, n: i128) -> Ordering {
        match self.int.cmp(&n) {
            Ordering::Equal if self.frac_nonzero() => Ordering::Greater,
            o => o,
        }
    }

    /// `int(60 * (value % 1))`.
    fn sixty_frac(&self) -> i128 {
        let mut num: i128 = 0;
        let mut den: i128 = 1;
        for &d in self.frac.iter().take(30) {
            num = num * 10 + i128::from(d);
            den *= 10;
        }
        num * 60 / den
    }
}

/// `parserinfo` lookups.
mod info {
    pub const JUMP: [&str; 18] = [
        " ", ".", ",", ";", "-", "/", "'", "at", "on", "and", "ad", "m", "t", "of", "st", "nd",
        "rd", "th",
    ];
    pub const WEEKDAYS: [&[&str]; 7] = [
        &["mon", "monday"],
        &["tue", "tuesday"],
        &["wed", "wednesday"],
        &["thu", "thursday"],
        &["fri", "friday"],
        &["sat", "saturday"],
        &["sun", "sunday"],
    ];
    pub const MONTHS: [&[&str]; 12] = [
        &["jan", "january"],
        &["feb", "february"],
        &["mar", "march"],
        &["apr", "april"],
        &["may"],
        &["jun", "june"],
        &["jul", "july"],
        &["aug", "august"],
        &["sep", "sept", "september"],
        &["oct", "october"],
        &["nov", "november"],
        &["dec", "december"],
    ];
    pub const HMS: [&[&str]; 3] = [
        &["h", "hour", "hours"],
        &["m", "minute", "minutes"],
        &["s", "second", "seconds"],
    ];
    pub const AMPM: [&[&str]; 2] = [&["am", "a"], &["pm", "p"]];
    pub const UTCZONE: [&str; 4] = ["UTC", "GMT", "Z", "z"];
    const UTCZONE_LOWER: [&str; 3] = ["utc", "gmt", "z"];

    fn lookup(table: &[&[&str]], name: &str) -> Option<i128> {
        let lower = name.to_lowercase();
        table
            .iter()
            .position(|names| names.contains(&lower.as_str()))
            .map(|i| i as i128)
    }

    pub fn jump(name: &str) -> bool {
        JUMP.contains(&name.to_lowercase().as_str())
    }
    pub fn weekday(name: &str) -> Option<i128> {
        lookup(&WEEKDAYS, name)
    }
    pub fn month(name: &str) -> Option<i128> {
        lookup(&MONTHS, name).map(|m| m + 1)
    }
    pub fn hms(name: &str) -> Option<i128> {
        lookup(&HMS, name)
    }
    pub fn ampm(name: &str) -> Option<i128> {
        lookup(&AMPM, name)
    }
    pub fn pertain(name: &str) -> bool {
        name.to_lowercase() == "of"
    }
    pub fn utczone(name: &str) -> bool {
        UTCZONE_LOWER.contains(&name.to_lowercase().as_str())
    }
    /// `tzoffset(name)`: `name in self._utczone` compares with the lower-case keys.
    pub fn tzoffset(name: &str) -> Option<i64> {
        UTCZONE_LOWER.contains(&name).then_some(0)
    }
}

/// `parserinfo.convertyear` with `_year` the year of the clock.
fn convertyear(year: i128, century_specified: bool, this_year: i128) -> i128 {
    let century = this_year / 100 * 100;
    let mut year = year;
    if year < 100 && !century_specified {
        year += century;
        if year >= this_year + 50 {
            year -= 100;
        } else if year < this_year - 50 {
            year += 100;
        }
    }
    year
}

/// `calendar.monthrange(year, month)[1]`.
fn monthrange_days(year: i128, month: i128) -> PyResult<i128> {
    if !(1..=12).contains(&month) {
        return Err(PyError::value(format!(
            "bad month number {month}; must be 1-12"
        )));
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    Ok(days[(month - 1) as usize])
}

/// A value `_ymd.append` receives.
enum YmdVal<'a> {
    Str(&'a str),
    Int(i128),
    Dec(&'a Dec),
}

#[derive(Default)]
struct Ymd {
    values: Vec<i128>,
    century_specified: bool,
    dstridx: Option<usize>,
    mstridx: Option<usize>,
    ystridx: Option<usize>,
}

impl Ymd {
    fn len(&self) -> usize {
        self.values.len()
    }

    fn could_be_day(&self, value: &Dec) -> PyResult<bool> {
        let in_range =
            |hi: i128| value.cmp_int(1) != Ordering::Less && value.cmp_int(hi) != Ordering::Greater;
        if self.dstridx.is_some() {
            Ok(false)
        } else if let Some(m) = self.mstridx {
            let month = self.values[m];
            match self.ystridx {
                None => Ok(in_range(monthrange_days(2000, month)?)),
                Some(y) => Ok(in_range(monthrange_days(self.values[y], month)?)),
            }
        } else {
            Ok(in_range(31))
        }
    }

    fn append(&mut self, val: YmdVal<'_>, label: Option<char>) -> PyResult<()> {
        let mut label = label;
        let int = match val {
            YmdVal::Str(s) => {
                if pystr::str_is_digit(s) && pystr::len(s) > 2 {
                    self.century_specified = true;
                    if !matches!(label, None | Some('Y')) {
                        return Err(PyError::value(label.map(String::from).unwrap_or_default()));
                    }
                    label = Some('Y');
                }
                pystr::int(s)?
            }
            YmdVal::Int(v) => {
                if v > 100 {
                    self.century_specified = true;
                    label = Some('Y');
                }
                v
            }
            YmdVal::Dec(d) => {
                if d.cmp_int(100) == Ordering::Greater {
                    self.century_specified = true;
                    label = Some('Y');
                }
                d.trunc()
            }
        };
        self.values.push(int);
        let idx = self.values.len() - 1;
        match label {
            Some('M') => {
                if self.mstridx.is_some() {
                    return Err(PyError::value("Month is already set"));
                }
                self.mstridx = Some(idx);
            }
            Some('D') => {
                if self.dstridx.is_some() {
                    return Err(PyError::value("Day is already set"));
                }
                self.dstridx = Some(idx);
            }
            Some('Y') => {
                if self.ystridx.is_some() {
                    return Err(PyError::value("Year is already set"));
                }
                self.ystridx = Some(idx);
            }
            _ => {}
        }
        Ok(())
    }

    #[allow(clippy::type_complexity)]
    fn resolve_ymd(
        &self,
        yearfirst: bool,
        dayfirst: bool,
    ) -> PyResult<(Option<i128>, Option<i128>, Option<i128>)> {
        let len_ymd = self.len();
        let mut strids: Vec<(char, usize)> = Vec::new();
        for (k, v) in [
            ('y', self.ystridx),
            ('m', self.mstridx),
            ('d', self.dstridx),
        ] {
            if let Some(v) = v {
                strids.push((k, v));
            }
        }
        if (len_ymd == strids.len() && !strids.is_empty()) || (len_ymd == 3 && strids.len() == 2) {
            // _resolve_from_stridxs
            if len_ymd == 3 && strids.len() == 2 {
                let used: Vec<usize> = strids.iter().map(|s| s.1).collect();
                let missing: Vec<usize> = (0..3).filter(|x| !used.contains(x)).collect();
                let key: Vec<char> = ['y', 'm', 'd']
                    .into_iter()
                    .filter(|k| !strids.iter().any(|s| s.0 == *k))
                    .collect();
                if missing.len() != 1 || key.len() != 1 {
                    return Err(PyError::new(Kind::AssertionError, ""));
                }
                strids.push((key[0], missing[0]));
            }
            if len_ymd != strids.len() {
                return Err(PyError::new(Kind::AssertionError, ""));
            }
            let get = |k: char| strids.iter().find(|s| s.0 == k).map(|s| self.values[s.1]);
            return Ok((get('y'), get('m'), get('d')));
        }
        let s = &self.values;
        let (mut year, mut month, mut day) = (None, None, None);
        let mstridx = self.mstridx;
        if len_ymd > 3 {
            return Err(PyError::value("More than three YMD values"));
        } else if len_ymd == 1 || (mstridx.is_some() && len_ymd == 2) {
            let other;
            if let Some(m) = mstridx {
                month = Some(s[m]);
                // self[mstridx - 1]: index -1 is the last element.
                other = if m == 0 { s[len_ymd - 1] } else { s[m - 1] };
            } else {
                other = s[0];
            }
            if len_ymd > 1 || mstridx.is_none() {
                if other > 31 {
                    year = Some(other);
                } else {
                    day = Some(other);
                }
            }
        } else if len_ymd == 2 {
            if s[0] > 31 {
                year = Some(s[0]);
                month = Some(s[1]);
            } else if s[1] > 31 {
                month = Some(s[0]);
                year = Some(s[1]);
            } else if dayfirst && s[1] <= 12 {
                day = Some(s[0]);
                month = Some(s[1]);
            } else {
                month = Some(s[0]);
                day = Some(s[1]);
            }
        } else if len_ymd == 3 {
            let (a, b, c) = (s[0], s[1], s[2]);
            let (y, m, d) = match mstridx {
                Some(0) => {
                    if b > 31 {
                        (b, a, c)
                    } else {
                        (c, a, b)
                    }
                }
                Some(1) => {
                    if a > 31 || (yearfirst && c <= 31) {
                        (a, b, c)
                    } else {
                        (c, b, a)
                    }
                }
                Some(2) => {
                    if b > 31 {
                        (b, c, a)
                    } else {
                        (a, c, b)
                    }
                }
                _ => {
                    if a > 31 || self.ystridx == Some(0) || (yearfirst && b <= 12 && c <= 31) {
                        if dayfirst && c <= 12 {
                            (a, c, b)
                        } else {
                            (a, b, c)
                        }
                    } else if a > 12 || (dayfirst && b <= 12) {
                        (c, b, a)
                    } else {
                        (c, a, b)
                    }
                }
            };
            year = Some(y);
            month = Some(m);
            day = Some(d);
        }
        Ok((year, month, day))
    }
}

#[derive(Default, Debug)]
struct Res {
    year: Option<i128>,
    month: Option<i128>,
    day: Option<i128>,
    weekday: Option<i128>,
    hour: Option<i128>,
    minute: Option<i128>,
    second: Option<i128>,
    microsecond: Option<i128>,
    tzname: Option<String>,
    tzoffset: Option<i64>,
    ampm: Option<i128>,
    century_specified: bool,
}

impl Res {
    fn len(&self) -> usize {
        [
            self.year,
            self.month,
            self.day,
            self.weekday,
            self.hour,
            self.minute,
            self.second,
            self.microsecond,
            self.ampm,
        ]
        .iter()
        .filter(|v| v.is_some())
        .count()
            + usize::from(self.tzname.is_some())
            + usize::from(self.tzoffset.is_some())
    }
}

/// The errors `_parse` turns into "no result": `IndexError` and `ValueError`.
fn caught(e: &PyError) -> bool {
    e.kind == Kind::IndexError || e.is_value_error()
}

fn index_error() -> PyError {
    PyError::new(Kind::IndexError, "list index out of range")
}

fn tok(l: &[String], i: usize) -> PyResult<&str> {
    l.get(i).map(String::as_str).ok_or_else(index_error)
}

fn int_of(s: &str) -> PyResult<i128> {
    pystr::int(s)
}

fn ampm_valid(hour: Option<i128>) -> PyResult<bool> {
    match hour {
        None => Err(PyError::value("No hour specified with AM or PM flag.")),
        Some(h) if !(0..=12).contains(&h) => {
            Err(PyError::value("Invalid hour specified for 12-hour clock."))
        }
        Some(_) => Ok(true),
    }
}

fn adjust_ampm(hour: i128, ampm: i128) -> i128 {
    if hour < 12 && ampm == 1 {
        hour + 12
    } else if hour == 12 && ampm == 0 {
        0
    } else {
        hour
    }
}

fn could_be_tzname(
    hour: Option<i128>,
    tzname: &Option<String>,
    tzoffset: Option<i64>,
    token: &str,
) -> bool {
    hour.is_some()
        && tzname.is_none()
        && tzoffset.is_none()
        && pystr::len(token) <= 5
        && (token.chars().all(|c| c.is_ascii_uppercase()) || info::UTCZONE.contains(&token))
}

fn parse_min_sec(value: &Dec) -> (i128, Option<i128>) {
    let minute = value.trunc();
    let second = value.frac_nonzero().then(|| value.sixty_frac());
    (minute, second)
}

fn parsems(value: &str) -> PyResult<(i128, i128)> {
    match value.split_once('.') {
        None => Ok((int_of(value)?, 0)),
        Some((i, f)) => {
            if f.contains('.') {
                return Err(PyError::value("too many values to unpack (expected 2)"));
            }
            let f6 = pystr::slice(&pystr::ljust(f, 6, '0'), None, Some(6));
            Ok((int_of(i)?, int_of(&f6)?))
        }
    }
}

fn find_hms_idx(idx: usize, tokens: &[String], allow_jump: bool) -> Option<usize> {
    let len_l = tokens.len();
    if idx + 1 < len_l && info::hms(&tokens[idx + 1]).is_some() {
        Some(idx + 1)
    } else if allow_jump
        && idx + 2 < len_l
        && tokens[idx + 1] == " "
        && info::hms(&tokens[idx + 2]).is_some()
    {
        Some(idx + 2)
    } else if idx > 0 && info::hms(&tokens[idx - 1]).is_some() {
        Some(idx - 1)
    } else if 1 < idx
        && idx == len_l - 1
        && tokens[idx - 1] == " "
        && info::hms(&tokens[idx - 2]).is_some()
    {
        Some(idx - 2)
    } else {
        None
    }
}

fn assign_hms(res: &mut Res, value_repr: &str, hms: i128) -> PyResult<()> {
    let value = Dec::parse(value_repr)?;
    match hms {
        0 => {
            res.hour = Some(value.trunc());
            if value.frac_nonzero() {
                res.minute = Some(value.sixty_frac());
            }
        }
        1 => {
            let (m, s) = parse_min_sec(&value);
            res.minute = Some(m);
            res.second = s;
        }
        2 => {
            let (s, us) = parsems(value_repr)?;
            res.second = Some(s);
            res.microsecond = Some(us);
        }
        _ => {}
    }
    Ok(())
}

fn parse_numeric_token(
    tokens: &mut [String],
    idx: usize,
    ymd: &mut Ymd,
    res: &mut Res,
) -> PyResult<usize> {
    let mut idx = idx;
    let value_repr = tokens[idx].clone();
    let value = Dec::parse(&value_repr).map_err(|_| PyError::value("Unknown numeric token"))?;
    let len_li = pystr::len(&value_repr);
    let len_l = tokens.len();
    let s = value_repr.as_str();
    let sl = |a: Option<isize>, b: Option<isize>| pystr::slice(s, a, b);
    if ymd.len() == 3
        && (len_li == 2 || len_li == 4)
        && res.hour.is_none()
        && (idx + 1 >= len_l || (tokens[idx + 1] != ":" && info::hms(&tokens[idx + 1]).is_none()))
    {
        res.hour = Some(int_of(&sl(None, Some(2)))?);
        if len_li == 4 {
            res.minute = Some(int_of(&sl(Some(2), None))?);
        }
    } else if len_li == 6 || (len_li > 6 && s.chars().position(|c| c == '.') == Some(6)) {
        if ymd.len() == 0 && !s.contains('.') {
            ymd.append(YmdVal::Str(&sl(None, Some(2))), None)?;
            ymd.append(YmdVal::Str(&sl(Some(2), Some(4))), None)?;
            ymd.append(YmdVal::Str(&sl(Some(4), None)), None)?;
        } else {
            res.hour = Some(int_of(&sl(None, Some(2)))?);
            res.minute = Some(int_of(&sl(Some(2), Some(4)))?);
            let (sec, us) = parsems(&sl(Some(4), None))?;
            res.second = Some(sec);
            res.microsecond = Some(us);
        }
    } else if len_li == 8 || len_li == 12 || len_li == 14 {
        ymd.append(YmdVal::Str(&sl(None, Some(4))), Some('Y'))?;
        ymd.append(YmdVal::Str(&sl(Some(4), Some(6))), None)?;
        ymd.append(YmdVal::Str(&sl(Some(6), Some(8))), None)?;
        if len_li > 8 {
            res.hour = Some(int_of(&sl(Some(8), Some(10)))?);
            res.minute = Some(int_of(&sl(Some(10), Some(12)))?);
            if len_li > 12 {
                res.second = Some(int_of(&sl(Some(12), None))?);
            }
        }
    } else if let Some(hms_idx) = find_hms_idx(idx, tokens, true) {
        // _parse_hms
        let hms = if hms_idx > idx {
            let h = info::hms(&tokens[hms_idx]);
            idx = hms_idx;
            h
        } else {
            info::hms(&tokens[hms_idx]).map(|h| h + 1)
        };
        if let Some(hms) = hms {
            assign_hms(res, &value_repr, hms)?;
        }
    } else if idx + 2 < len_l && tokens[idx + 1] == ":" {
        res.hour = Some(value.trunc());
        let v2 = Dec::parse(&tokens[idx + 2])?;
        let (m, sec) = parse_min_sec(&v2);
        res.minute = Some(m);
        res.second = sec;
        if idx + 4 < len_l && tokens[idx + 3] == ":" {
            let (sec, us) = parsems(&tokens[idx + 4])?;
            res.second = Some(sec);
            res.microsecond = Some(us);
            idx += 2;
        }
        idx += 2;
    } else if idx + 1 < len_l && matches!(tokens[idx + 1].as_str(), "-" | "/" | ".") {
        let sep = tokens[idx + 1].clone();
        ymd.append(YmdVal::Str(&value_repr), None)?;
        if idx + 2 < len_l && !info::jump(&tokens[idx + 2]) {
            if pystr::str_is_digit(&tokens[idx + 2]) {
                ymd.append(YmdVal::Str(&tokens[idx + 2]), None)?;
            } else {
                match info::month(&tokens[idx + 2]) {
                    Some(m) => ymd.append(YmdVal::Int(m), Some('M'))?,
                    None => return Err(PyError::value("")),
                }
            }
            if idx + 3 < len_l && tokens[idx + 3] == sep {
                let t4 = tok(tokens, idx + 4)?.to_owned();
                match info::month(&t4) {
                    Some(m) => ymd.append(YmdVal::Int(m), Some('M'))?,
                    None => ymd.append(YmdVal::Str(&t4), None)?,
                }
                idx += 2;
            }
            idx += 1;
        }
        idx += 1;
    } else if idx + 1 >= len_l || info::jump(&tokens[idx + 1]) {
        if idx + 2 < len_l && info::ampm(&tokens[idx + 2]).is_some() {
            let hour = value.trunc();
            res.hour = Some(adjust_ampm(hour, info::ampm(&tokens[idx + 2]).unwrap_or(0)));
            idx += 1;
        } else {
            ymd.append(YmdVal::Dec(&value), None)?;
        }
        idx += 1;
    } else if info::ampm(&tokens[idx + 1]).is_some()
        && value.cmp_int(0) != Ordering::Less
        && value.cmp_int(24) == Ordering::Less
    {
        let hour = value.trunc();
        res.hour = Some(adjust_ampm(hour, info::ampm(&tokens[idx + 1]).unwrap_or(0)));
        idx += 1;
    } else if ymd.could_be_day(&value)? {
        ymd.append(YmdVal::Dec(&value), None)?;
    } else {
        return Err(PyError::value(""));
    }
    Ok(idx)
}

/// `parser._parse(timestr, dayfirst, yearfirst)` (not fuzzy).
fn parse_tokens(
    timestr: &str,
    dayfirst: bool,
    yearfirst: bool,
    this_year: i128,
) -> PyResult<Option<Res>> {
    let mut res = Res::default();
    let mut l = split(timestr);
    let mut ymd = Ymd::default();
    let len_l = l.len();
    let mut i = 0;
    let body = (|| -> PyResult<()> {
        while i < len_l {
            let value_repr = l[i].clone();
            let numeric = pystr::float(&value_repr).is_ok();
            if numeric {
                i = parse_numeric_token(&mut l, i, &mut ymd, &mut res)?;
            } else if let Some(wd) = info::weekday(&l[i]) {
                res.weekday = Some(wd);
            } else if let Some(m) = info::month(&l[i]) {
                ymd.append(YmdVal::Int(m), Some('M'))?;
                if i + 1 < len_l {
                    if l[i + 1] == "-" || l[i + 1] == "/" {
                        let sep = l[i + 1].clone();
                        let t2 = tok(&l, i + 2)?.to_owned();
                        ymd.append(YmdVal::Str(&t2), None)?;
                        if i + 3 < len_l && l[i + 3] == sep {
                            let t4 = tok(&l, i + 4)?.to_owned();
                            ymd.append(YmdVal::Str(&t4), None)?;
                            i += 2;
                        }
                        i += 2;
                    } else if i + 4 < len_l
                        && l[i + 1] == " "
                        && l[i + 3] == " "
                        && info::pertain(&l[i + 2])
                    {
                        if pystr::str_is_digit(&l[i + 4]) {
                            let value = int_of(&l[i + 4])?;
                            let year = convertyear(value, false, this_year).to_string();
                            ymd.append(YmdVal::Str(&year), Some('Y'))?;
                        }
                        i += 4;
                    }
                }
            } else if let Some(value) = info::ampm(&l[i]) {
                if ampm_valid(res.hour)? {
                    res.hour = res.hour.map(|h| adjust_ampm(h, value));
                    res.ampm = Some(value);
                }
            } else if could_be_tzname(res.hour, &res.tzname, res.tzoffset, &l[i]) {
                res.tzname = Some(l[i].clone());
                res.tzoffset = info::tzoffset(&l[i]);
                if i + 1 < len_l && (l[i + 1] == "+" || l[i + 1] == "-") {
                    l[i + 1] = if l[i + 1] == "+" {
                        "-".to_owned()
                    } else {
                        "+".to_owned()
                    };
                    res.tzoffset = None;
                    if info::utczone(&l[i]) {
                        res.tzname = None;
                    }
                }
            } else if res.hour.is_some() && (l[i] == "+" || l[i] == "-") {
                let signal: i64 = if l[i] == "+" { 1 } else { -1 };
                let t1 = tok(&l, i + 1)?.to_owned();
                let len_li = pystr::len(&t1);
                let (hour_offset, min_offset);
                if len_li == 4 {
                    hour_offset = int_of(&pystr::slice(&t1, None, Some(2)))?;
                    min_offset = int_of(&pystr::slice(&t1, Some(2), None))?;
                } else if i + 2 < len_l && l[i + 2] == ":" {
                    hour_offset = int_of(&t1)?;
                    min_offset = int_of(tok(&l, i + 3)?)?;
                    i += 2;
                } else if len_li <= 2 {
                    hour_offset = int_of(&pystr::slice(&t1, None, Some(2)))?;
                    min_offset = 0;
                } else {
                    return Err(PyError::value(timestr));
                }
                let total = hour_offset
                    .saturating_mul(3600)
                    .saturating_add(min_offset.saturating_mul(60));
                res.tzoffset = Some(signal * i64::try_from(total).unwrap_or(i64::MAX));
                if i + 5 < len_l
                    && info::jump(&l[i + 2])
                    && l[i + 3] == "("
                    && l[i + 5] == ")"
                    && 3 <= pystr::len(&l[i + 4])
                    && could_be_tzname(res.hour, &res.tzname, None, &l[i + 4])
                {
                    res.tzname = Some(l[i + 4].clone());
                    i += 4;
                }
                i += 1;
            } else if !info::jump(&l[i]) {
                return Err(PyError::value(timestr));
            }
            i += 1;
        }
        let (year, month, day) = ymd.resolve_ymd(yearfirst, dayfirst)?;
        res.century_specified = ymd.century_specified;
        res.year = year;
        res.month = month;
        res.day = day;
        Ok(())
    })();
    match body {
        Ok(()) => {}
        Err(e) if caught(&e) => return Ok(None),
        Err(e) => return Err(e),
    }
    // info.validate(res)
    if let Some(y) = res.year {
        res.year = Some(convertyear(y, res.century_specified, this_year));
    }
    if (res.tzoffset == Some(0) && res.tzname.as_deref().is_none_or(str::is_empty))
        || matches!(res.tzname.as_deref(), Some("Z") | Some("z"))
    {
        res.tzname = Some("UTC".to_owned());
        res.tzoffset = Some(0);
    } else if res.tzoffset != Some(0)
        && res
            .tzname
            .as_deref()
            .is_some_and(|n| !n.is_empty() && info::utczone(n))
    {
        res.tzoffset = Some(0);
    }
    Ok(Some(res))
}

/// C `int` conversion of `datetime.replace` arguments (Argument Clinic `int`,
/// `PyLong_AsInt`: one message for every value outside the C `int` range).
fn c_int(v: i128) -> PyResult<i64> {
    if v > i128::from(i32::MAX) || v < i128::from(i32::MIN) {
        return Err(PyError::overflow(
            "Python int too large to convert to C int",
        ));
    }
    Ok(v as i64)
}

/// `dateutil.parser.parse(timestr, dayfirst, yearfirst)` with the clock of the context.
///
/// # Errors
///
/// `ParserError` (a `ValueError`) as dateutil raises it, `OverflowError` for fields that
/// do not fit a C `int`, and the errors of the date arithmetic.
pub fn parse(timestr: &str, dayfirst: bool, yearfirst: bool) -> PyResult<Parsed> {
    let now = naive_now()?;
    let default = Naive {
        hour: 0,
        minute: 0,
        second: 0,
        microsecond: 0,
        ..now
    };
    let this_year = i128::from(now.year);
    let perr = |msg: &str| PyError::new(Kind::DateutilParserError, format!("{msg}: {timestr}"));
    let Some(res) = parse_tokens(timestr, dayfirst, yearfirst, this_year)? else {
        return Err(perr("Unknown string format"));
    };
    if res.len() == 0 {
        return Err(perr("String does not contain a date"));
    }
    // _build_naive
    let build = || -> PyResult<Naive> {
        let mut y = i128::from(default.year);
        let mut mo = i128::from(default.month);
        let mut d = i128::from(default.day);
        let mut h = 0i128;
        let mut mi = 0i128;
        let mut s = 0i128;
        let mut us = 0i128;
        if let Some(v) = res.year {
            y = v;
        }
        if let Some(v) = res.month {
            mo = v;
        }
        if let Some(v) = res.day {
            d = v;
        }
        if res.day.is_none() {
            let days = monthrange_days(y, mo)?;
            if d > days {
                d = days;
            }
        }
        if let Some(v) = res.hour {
            h = v;
        }
        if let Some(v) = res.minute {
            mi = v;
        }
        if let Some(v) = res.second {
            s = v;
        }
        if let Some(v) = res.microsecond {
            us = v;
        }
        let naive = Naive::new(
            c_int(y)?,
            c_int(mo)?,
            c_int(d)?,
            c_int(h)?,
            c_int(mi)?,
            c_int(s)?,
            c_int(us)?,
        )?;
        if let (Some(wd), true) = (res.weekday, res.day.is_none_or(|d| d == 0)) {
            // relativedelta(weekday=wd): the next such weekday, today included.
            let jump = crate::pyint::modulo(7 - i64::from(naive.weekday()) + wd as i64, 7);
            return naive.add(&TimeDelta::from_whole_seconds(jump * 86400)?);
        }
        Ok(naive)
    };
    let naive = match build() {
        Ok(n) => n,
        Err(e) if e.is_value_error() => {
            return Err(PyError::new(
                Kind::DateutilParserError,
                format!("{}: {timestr}", e.message),
            ));
        }
        Err(e) => return Err(e),
    };
    // _build_tzaware (no tzinfos); time.tzname of the C library's zone.
    let (std_name, dst_name) = c_tzname()?;
    let tz = if let Some(name) = res
        .tzname
        .as_deref()
        .filter(|n| !n.is_empty() && (*n == std_name || *n == dst_name))
    {
        let _ = name;
        Some(local_tz()?)
    } else if res.tzoffset == Some(0) {
        Some(ParsedTz::Utc)
    } else if let Some(off) = res.tzoffset.filter(|&o| o != 0) {
        Some(ParsedTz::Offset(res.tzname.clone(), off))
    } else {
        // Naive, also for a name dateutil does not understand (it warns).
        None
    };
    Ok(Parsed { naive, tz })
}

/// `time.tzname` of the C library's zone.
fn c_tzname() -> PyResult<(String, String)> {
    match crate::context::system_zone()? {
        None => Ok(("UTC".to_owned(), "UTC".to_owned())),
        Some((key, _)) => Err(PyError::new(
            Kind::NotImplementedError,
            format!("dateutil time zone names of the C library zone {key} are not ported"),
        )),
    }
}

/// `tz.tzlocal()` of the C library's zone, as pendulum sees it.
fn local_tz() -> PyResult<ParsedTz> {
    match crate::context::system_zone()? {
        None => Ok(ParsedTz::Utc),
        Some((key, _)) => Err(PyError::new(
            Kind::NotImplementedError,
            format!("dateutil tzlocal() of {key} is not ported"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timelex() {
        assert_eq!(
            split("Sep.20.2009 4:30:21.447"),
            [
                "Sep", ".", "20", ".", "2009", " ", "4", ":", "30", ":", "21.447"
            ]
        );
        assert_eq!(split("1,5 hours"), ["1", ",", "5", " ", "hours"]);
        assert_eq!(split("12,5"), ["12.5"]);
    }

    #[test]
    fn errors() {
        assert!(Dec::parse("1.5").is_ok());
        assert!(Dec::parse("x").is_err());
    }
}
