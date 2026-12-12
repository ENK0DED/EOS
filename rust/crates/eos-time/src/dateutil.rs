//! The date-time parser of python-dateutil 2.9.0 (`dateutil/parser/_parser.py`), as
//! pendulum's non-strict parsing calls it: `parse(text, dayfirst=False, yearfirst=True)`
//! with the default `parserinfo` (English names) and no `tzinfos`.
//!
//! The numbers of the reference are Python `int` and `decimal.Decimal` under the
//! default context; here they are [`BigInt`] and [`Decimal`]. The year of the
//! default parser (`parserinfo._year`) and `time.tzname` are process state
//! ([`crate::context::Context::parser_year`], [`crate::context::Context::time_module`]);
//! `tz.tzlocal()` follows the C library's zone of the context.

use std::cmp::Ordering;

use crate::datetime::{Naive, naive_now_fold};
use crate::error::{Kind, PyError, PyResult};
use crate::pydecimal::Decimal;
use crate::pyint::{self, BigInt};
use crate::pystr;
use crate::timedelta::TimeDelta;

/// The time zone `_build_tzaware` attaches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParsedTz {
    /// `tz.UTC`.
    Utc,
    /// `tz.tzoffset(name, seconds)` (seconds within the range of `timedelta`).
    Offset(Option<String>, i64),
    /// `tz.tzlocal()`.
    Local,
}

/// `parse()` result: naive fields and the time zone.
#[derive(Clone, Debug)]
pub struct Parsed {
    /// Fields.
    pub naive: Naive,
    /// `fold` (kept from `datetime.now()` by `default.replace(...)`).
    pub fold: u8,
    /// Time zone, None: naive.
    pub tz: Option<ParsedTz>,
}

fn big(v: i64) -> BigInt {
    BigInt::from(v)
}

fn gt(v: &BigInt, n: i64) -> bool {
    *v > big(n)
}

fn le(v: &BigInt, n: i64) -> bool {
    *v <= big(n)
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

/// `parserinfo` lookups (keys compared with `str.lower()`).
mod info {
    use crate::pystr;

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

    fn lookup(table: &[&[&str]], name: &str) -> Option<i64> {
        let lower = pystr::lower(name);
        table
            .iter()
            .position(|names| names.contains(&lower.as_str()))
            .map(|i| i as i64)
    }

    pub fn jump(name: &str) -> bool {
        JUMP.contains(&pystr::lower(name).as_str())
    }
    pub fn weekday(name: &str) -> Option<i64> {
        lookup(&WEEKDAYS, name)
    }
    pub fn month(name: &str) -> Option<i64> {
        lookup(&MONTHS, name).map(|m| m + 1)
    }
    pub fn hms(name: &str) -> Option<i64> {
        lookup(&HMS, name)
    }
    pub fn ampm(name: &str) -> Option<i64> {
        lookup(&AMPM, name)
    }
    pub fn pertain(name: &str) -> bool {
        pystr::lower(name) == "of"
    }
    pub fn utczone(name: &str) -> bool {
        UTCZONE_LOWER.contains(&pystr::lower(name).as_str())
    }
    /// `tzoffset(name)`: `name in self._utczone` compares with the lower-case keys.
    pub fn tzoffset(name: &str) -> Option<i64> {
        UTCZONE_LOWER.contains(&name).then_some(0)
    }
}

/// `parserinfo.convertyear` with `_year` the parser's year.
fn convertyear(year: &BigInt, century_specified: bool, this_year: i64) -> PyResult<BigInt> {
    if year.is_negative() {
        return Err(PyError::new(Kind::AssertionError, ""));
    }
    let century = pyint::floor_div(this_year, 100) * 100;
    let mut year = year.clone();
    if !century_specified && year < big(100) {
        year = year.add(&big(century));
        if year >= big(this_year + 50) {
            year = year.sub(&big(100));
        } else if year < big(this_year - 50) {
            year = year.add(&big(100));
        }
    }
    Ok(year)
}

/// `calendar.monthrange(year, month)[1]`.
fn monthrange_days(year: &BigInt, month: &BigInt) -> PyResult<i64> {
    let m = month.to_i64().filter(|m| (1..=12).contains(m));
    let Some(m) = m else {
        return Err(PyError::value(format!(
            "bad month number {month}; must be 1-12"
        )));
    };
    let r = |d: i64| year.divmod_i64(d).1 == 0;
    let leap = r(4) && (!r(100) || r(400));
    const DAYS: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    Ok(DAYS[(m - 1) as usize] + i64::from(m == 2 && leap))
}

/// A value `_ymd.append` receives.
enum YmdVal<'a> {
    Str(&'a str),
    Int(i64),
    Dec(&'a Decimal),
}

#[derive(Default)]
struct Ymd {
    values: Vec<BigInt>,
    century_specified: bool,
    dstridx: Option<usize>,
    mstridx: Option<usize>,
    ystridx: Option<usize>,
}

impl Ymd {
    fn len(&self) -> usize {
        self.values.len()
    }

    fn could_be_day(&self, value: &Decimal) -> PyResult<bool> {
        let in_range = |hi: i64| {
            value.cmp_int(&big(1)) != Ordering::Less && value.cmp_int(&big(hi)) != Ordering::Greater
        };
        if self.dstridx.is_some() {
            Ok(false)
        } else if let Some(m) = self.mstridx {
            let month = &self.values[m];
            match self.ystridx {
                None => Ok(in_range(monthrange_days(&big(2000), month)?)),
                Some(y) => Ok(in_range(monthrange_days(&self.values[y], month)?)),
            }
        } else {
            Ok(in_range(31))
        }
    }

    fn append(&mut self, val: YmdVal<'_>, label: Option<char>) -> PyResult<()> {
        let mut label = label;
        let check = |label: Option<char>| -> PyResult<()> {
            if matches!(label, None | Some('Y')) {
                Ok(())
            } else {
                Err(PyError::value(label.map(String::from).unwrap_or_default()))
            }
        };
        let int = match val {
            YmdVal::Str(s) => {
                if pystr::str_is_digit(s) && pystr::len(s) > 2 {
                    self.century_specified = true;
                    check(label)?;
                    label = Some('Y');
                }
                pystr::int(s)?
            }
            YmdVal::Int(v) => {
                if v > 100 {
                    self.century_specified = true;
                    check(label)?;
                    label = Some('Y');
                }
                big(v)
            }
            YmdVal::Dec(d) => {
                if d.cmp_int(&big(100)) == Ordering::Greater {
                    self.century_specified = true;
                    check(label)?;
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
    ) -> PyResult<(Option<BigInt>, Option<BigInt>, Option<BigInt>)> {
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
            let get = |k: char| {
                strids
                    .iter()
                    .find(|s| s.0 == k)
                    .map(|s| self.values[s.1].clone())
            };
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
                month = Some(s[m].clone());
                // self[mstridx - 1]: index -1 is the last element.
                other = if m == 0 { &s[len_ymd - 1] } else { &s[m - 1] };
            } else {
                other = &s[0];
            }
            if len_ymd > 1 || mstridx.is_none() {
                if gt(other, 31) {
                    year = Some(other.clone());
                } else {
                    day = Some(other.clone());
                }
            }
        } else if len_ymd == 2 {
            if gt(&s[0], 31) {
                year = Some(s[0].clone());
                month = Some(s[1].clone());
            } else if gt(&s[1], 31) {
                month = Some(s[0].clone());
                year = Some(s[1].clone());
            } else if dayfirst && le(&s[1], 12) {
                day = Some(s[0].clone());
                month = Some(s[1].clone());
            } else {
                month = Some(s[0].clone());
                day = Some(s[1].clone());
            }
        } else if len_ymd == 3 {
            let (a, b, c) = (&s[0], &s[1], &s[2]);
            let (y, m, d) = match mstridx {
                Some(0) => {
                    if gt(b, 31) {
                        (b, a, c)
                    } else {
                        (c, a, b)
                    }
                }
                Some(1) => {
                    if gt(a, 31) || (yearfirst && le(c, 31)) {
                        (a, b, c)
                    } else {
                        (c, b, a)
                    }
                }
                Some(2) => {
                    if gt(b, 31) {
                        (b, c, a)
                    } else {
                        (a, c, b)
                    }
                }
                _ => {
                    if gt(a, 31) || self.ystridx == Some(0) || (yearfirst && le(b, 12) && le(c, 31))
                    {
                        if dayfirst && le(c, 12) {
                            (a, c, b)
                        } else {
                            (a, b, c)
                        }
                    } else if gt(a, 12) || (dayfirst && le(b, 12)) {
                        (c, b, a)
                    } else {
                        (c, a, b)
                    }
                }
            };
            year = Some(y.clone());
            month = Some(m.clone());
            day = Some(d.clone());
        }
        Ok((year, month, day))
    }
}

/// The fields `parser._parse` found (`_result`), each `None` where the string has none.
#[derive(Default, Debug)]
pub struct Res {
    /// `year`.
    pub year: Option<BigInt>,
    /// `month`.
    pub month: Option<BigInt>,
    /// `day`.
    pub day: Option<BigInt>,
    /// `weekday` (Monday 0).
    pub weekday: Option<i64>,
    /// `hour`.
    pub hour: Option<BigInt>,
    /// `minute`.
    pub minute: Option<BigInt>,
    /// `second`.
    pub second: Option<BigInt>,
    /// `microsecond`.
    pub microsecond: Option<BigInt>,
    /// `tzname`.
    pub tzname: Option<String>,
    /// `tzoffset` in seconds.
    pub tzoffset: Option<BigInt>,
    /// `ampm`.
    pub ampm: Option<i64>,
    /// `century_specified`.
    pub century_specified: bool,
}

impl Res {
    fn len(&self) -> usize {
        [
            &self.year,
            &self.month,
            &self.day,
            &self.hour,
            &self.minute,
            &self.second,
            &self.microsecond,
            &self.tzoffset,
        ]
        .iter()
        .filter(|v| v.is_some())
        .count()
            + usize::from(self.weekday.is_some())
            + usize::from(self.ampm.is_some())
            + usize::from(self.tzname.is_some())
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

fn int_of(s: &str) -> PyResult<BigInt> {
    pystr::int(s)
}

fn ampm_valid(hour: Option<&BigInt>) -> PyResult<bool> {
    match hour {
        None => Err(PyError::value("No hour specified with AM or PM flag.")),
        Some(h) if h.is_negative() || gt(h, 12) => {
            Err(PyError::value("Invalid hour specified for 12-hour clock."))
        }
        Some(_) => Ok(true),
    }
}

fn adjust_ampm(hour: BigInt, ampm: i64) -> BigInt {
    if hour < big(12) && ampm == 1 {
        hour.add(&big(12))
    } else if hour == big(12) && ampm == 0 {
        big(0)
    } else {
        hour
    }
}

fn could_be_tzname(
    hour: Option<&BigInt>,
    tzname: &Option<String>,
    tzoffset: Option<&BigInt>,
    token: &str,
) -> bool {
    hour.is_some()
        && tzname.is_none()
        && tzoffset.is_none()
        && pystr::len(token) <= 5
        && (token.chars().all(|c| c.is_ascii_uppercase()) || info::UTCZONE.contains(&token))
}

/// `int(60 * (value % 1))` if `value % 1`, else None.
fn sixty_frac(value: &Decimal) -> PyResult<Option<BigInt>> {
    let rem = value.rem_one()?;
    Ok(rem.is_nonzero().then(|| rem.times_sixty().trunc()))
}

fn parse_min_sec(value: &Decimal) -> PyResult<(BigInt, Option<BigInt>)> {
    let minute = value.trunc();
    Ok((minute, sixty_frac(value)?))
}

fn parsems(value: &str) -> PyResult<(BigInt, BigInt)> {
    match value.split_once('.') {
        None => Ok((int_of(value)?, big(0))),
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

fn assign_hms(res: &mut Res, value_repr: &str, hms: i64) -> PyResult<()> {
    let value = Decimal::from_token(value_repr)?;
    match hms {
        0 => {
            res.hour = Some(value.trunc());
            if let Some(m) = sixty_frac(&value)? {
                res.minute = Some(m);
            }
        }
        1 => {
            let (m, s) = parse_min_sec(&value)?;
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
    let value = Decimal::from_token(&value_repr)
        .map_err(|e| PyError::value("Unknown numeric token").from_cause(e))?;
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
        let v2 = Decimal::from_token(&tokens[idx + 2])?;
        let (m, sec) = parse_min_sec(&v2)?;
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
        && value.cmp_int(&big(0)) != Ordering::Less
        && value.cmp_int(&big(24)) == Ordering::Less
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
    this_year: i64,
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
                            let year = convertyear(&value, false, this_year)?.to_str_checked()?;
                            ymd.append(YmdVal::Str(&year), Some('Y'))?;
                        }
                        i += 4;
                    }
                }
            } else if let Some(value) = info::ampm(&l[i]) {
                if ampm_valid(res.hour.as_ref())? {
                    res.hour = res.hour.take().map(|h| adjust_ampm(h, value));
                    res.ampm = Some(value);
                }
            } else if could_be_tzname(res.hour.as_ref(), &res.tzname, res.tzoffset.as_ref(), &l[i])
            {
                res.tzname = Some(l[i].clone());
                res.tzoffset = info::tzoffset(&l[i]).map(big);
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
                    min_offset = big(0);
                } else {
                    return Err(PyError::value(timestr));
                }
                let total = hour_offset.mul_i64(3600).add(&min_offset.mul_i64(60));
                res.tzoffset = Some(total.mul_i64(signal));
                if i + 5 < len_l
                    && info::jump(&l[i + 2])
                    && l[i + 3] == "("
                    && l[i + 5] == ")"
                    && 3 <= pystr::len(&l[i + 4])
                    && could_be_tzname(res.hour.as_ref(), &res.tzname, None, &l[i + 4])
                {
                    res.tzname = Some(l[i + 4].clone());
                    i += 4;
                }
                i += 1;
            } else if !info::jump(&l[i]) {
                return Err(PyError::value(""));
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
    if let Some(y) = &res.year {
        res.year = Some(convertyear(y, res.century_specified, this_year)?);
    }
    let zero = big(0);
    if (res.tzoffset.as_ref() == Some(&zero) && res.tzname.as_deref().is_none_or(str::is_empty))
        || matches!(res.tzname.as_deref(), Some("Z") | Some("z"))
    {
        res.tzname = Some("UTC".to_owned());
        res.tzoffset = Some(zero);
    } else if res.tzoffset.as_ref() != Some(&zero)
        && res
            .tzname
            .as_deref()
            .is_some_and(|n| !n.is_empty() && info::utczone(n))
    {
        res.tzoffset = Some(zero);
    }
    Ok(Some(res))
}

/// `tz.tzlocal()` of the process: the C library's zone through the `time` module.
struct TzLocal {
    names: (String, String),
    timezone: i64,
    dst_saved: i64,
    hasdst: bool,
}

impl TzLocal {
    fn new() -> PyResult<TzLocal> {
        let m = crate::context::current().time_module()?;
        let dst = if m.daylight { m.altzone } else { m.timezone };
        let dst_saved = m.timezone - dst;
        Ok(TzLocal {
            names: m.tzname,
            timezone: m.timezone,
            dst_saved,
            hasdst: dst_saved != 0,
        })
    }

    /// `_naive_is_dst(dt)`: `time.localtime(timestamp + time.timezone).tm_isdst`.
    fn naive_is_dst(&self, n: &Naive) -> PyResult<bool> {
        let ts = n.sub(&crate::datetime::epoch())?.total_seconds() + self.timezone as f64;
        let t = ts.floor();
        if !(-9.223_372_036_854_776e18..9.223_372_036_854_776e18).contains(&t) {
            return Err(PyError::overflow(
                "timestamp out of range for platform time_t",
            ));
        }
        #[allow(clippy::cast_possible_truncation)]
        let tm = crate::context::current().c_zone()?.localtime(t as i64)?;
        Ok(tm.isdst)
    }

    /// `_isdst(dt)`.
    fn isdst(&self, n: &Naive, fold: u8) -> PyResult<bool> {
        if !self.hasdst {
            return Ok(false);
        }
        let dstval = self.naive_is_dst(n)?;
        // is_ambiguous(dt)
        let naive_dst = self.naive_is_dst(n)?;
        let ambiguous = !naive_dst && {
            let earlier = n.add(&TimeDelta::from_whole_seconds(self.dst_saved)?.neg()?)?;
            naive_dst != self.naive_is_dst(&earlier)?
        };
        if ambiguous {
            return Ok(fold == 0);
        }
        Ok(dstval)
    }

    fn tzname(&self, n: &Naive, fold: u8) -> PyResult<String> {
        Ok(if self.isdst(n, fold)? {
            self.names.1.clone()
        } else {
            self.names.0.clone()
        })
    }
}

/// `pendulum._safe_timezone(tz.tzlocal())` with `dt=None`: `tzname(None)` raises for a
/// zone with DST (`_naive_is_dst(None)`), else `UTC` by name or the standard offset.
///
/// # Errors
///
/// `AttributeError` for a zone with DST.
pub fn safe_tzlocal() -> PyResult<crate::tz::Tz> {
    let local = TzLocal::new()?;
    if local.hasdst {
        return Err(PyError::new(
            Kind::AttributeError,
            "'NoneType' object has no attribute 'replace'",
        ));
    }
    if local.names.0 == "UTC" {
        return Ok(crate::tz::utc());
    }
    crate::tz::fixed_timezone(&big(-local.timezone))
}

/// `DEFAULTPARSER._parse(timestr, dayfirst=dayfirst, yearfirst=yearfirst)[0]` in the
/// process of the context: the fields found, `None` where `_parse` finds no result.
///
/// # Errors
///
/// The errors `_parse` does not catch, such as `decimal.InvalidOperation`.
pub fn parse_fields(timestr: &str, dayfirst: bool, yearfirst: bool) -> PyResult<Option<Res>> {
    let this_year = crate::context::current().parser_year()?;
    parse_tokens(timestr, dayfirst, yearfirst, this_year)
}

/// `dateutil.parser.parse(timestr, dayfirst, yearfirst)` in the process of the context.
///
/// # Errors
///
/// `ParserError` (a `ValueError`) as dateutil raises it, `OverflowError` for fields that
/// do not fit a C `int`, `decimal.InvalidOperation` for numbers of more than 28 integer
/// digits with a fraction, and the errors of the date arithmetic and the C library.
pub fn parse(timestr: &str, dayfirst: bool, yearfirst: bool) -> PyResult<Parsed> {
    let (now, now_fold) = naive_now_fold()?;
    let default = Naive {
        hour: 0,
        minute: 0,
        second: 0,
        microsecond: 0,
        ..now
    };
    let this_year = crate::context::current().parser_year()?;
    let perr = |msg: &str| PyError::new(Kind::DateutilParserError, format!("{msg}: {timestr}"));
    let Some(res) = parse_tokens(timestr, dayfirst, yearfirst, this_year)? else {
        return Err(perr("Unknown string format"));
    };
    if res.len() == 0 {
        return Err(perr("String does not contain a date"));
    }
    // _build_naive
    let build = || -> PyResult<(Naive, u8)> {
        let y = res.year.clone().unwrap_or_else(|| big(default.year));
        let mo = res
            .month
            .clone()
            .unwrap_or_else(|| big(i64::from(default.month)));
        let mut d = res.day.clone();
        if res.day.is_none() {
            let days = monthrange_days(&y, &mo)?;
            if i64::from(default.day) > days {
                d = Some(big(days));
            }
        }
        // default.replace(**repl): C int conversions in the order of the arguments.
        let conv = |v: &Option<BigInt>, dflt: i64| -> PyResult<i64> {
            v.as_ref()
                .map_or(Ok(dflt), |v| pyint::c_int(v).map(i64::from))
        };
        let year = conv(&res.year, default.year)?;
        let month = conv(&res.month, i64::from(default.month))?;
        let day = conv(&d, i64::from(default.day))?;
        let hour = conv(&res.hour, 0)?;
        let minute = conv(&res.minute, 0)?;
        let second = conv(&res.second, 0)?;
        let microsecond = conv(&res.microsecond, 0)?;
        let naive = Naive::new(year, month, day, hour, minute, second, microsecond)?;
        if let (Some(wd), true) = (res.weekday, res.day.as_ref().is_none_or(BigInt::is_zero)) {
            // relativedelta(weekday=wd): the next such weekday, today included.
            let jump = pyint::modulo(7 - i64::from(naive.weekday()) + wd, 7);
            return Ok((naive.add(&TimeDelta::from_whole_seconds(jump * 86400)?)?, 0));
        }
        Ok((naive, now_fold))
    };
    let (naive, mut fold) = match build() {
        Ok(n) => n,
        Err(e) if e.is_value_error() => {
            let message = format!("{}: {timestr}", e.message);
            return Err(PyError::new(Kind::DateutilParserError, message).from_cause(e));
        }
        Err(e) => return Err(e),
    };
    // _build_tzaware (no tzinfos).
    let zero = big(0);
    let named = res.tzname.as_deref().filter(|n| !n.is_empty());
    let tz = if let Some(name) = named.filter(|n| {
        crate::context::current()
            .time_module()
            .is_ok_and(|m| *n == m.tzname.0 || *n == m.tzname.1)
    }) {
        let local = TzLocal::new()?;
        // _assign_tzname(aware, res.tzname): the enfolded value is the result.
        if local.tzname(&naive, fold)? != name {
            let enfolded = local.tzname(&naive, 1)?;
            if enfolded == name {
                fold = 1;
            }
        }
        if local.tzname(&naive, fold)? != name && info::UTCZONE.contains(&name) {
            Some(ParsedTz::Utc)
        } else {
            Some(ParsedTz::Local)
        }
    } else if res.tzoffset.as_ref() == Some(&zero) {
        Some(ParsedTz::Utc)
    } else if let Some(off) = res.tzoffset.as_ref().filter(|o| !o.is_zero()) {
        // tzoffset(name, offset): timedelta(seconds=offset).
        let delta = TimeDelta::from_big_microseconds(&off.mul_i64(1_000_000))?;
        Some(ParsedTz::Offset(
            res.tzname.clone(),
            delta.days() * 86_400 + delta.seconds(),
        ))
    } else {
        // Naive, also for a name dateutil does not understand (it warns).
        None
    };
    if named.is_some() {
        // `res.tzname in time.tzname` raised nothing; errors of the module values come
        // from Python's start, which would have failed.
        crate::context::current().time_module()?;
    }
    Ok(Parsed { naive, fold, tz })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fold_of_the_zone_name() {
        // dateutil.parser.parse(text) with TZ=America/New_York (CPython 3.13, dateutil
        // 2.9.0): the name of the second 01:30 gives fold 1.
        use crate::context::{Clock, Context, Environ, with_context};
        for (text, fold) in [("2024-11-03 01:30 EST", 1), ("2024-11-03 01:30 EDT", 0)] {
            let ctx = Context::new(
                crate::tzdb::TzSource::Bundled,
                Environ::tz("America/New_York"),
                Clock::Frozen(1_718_446_830_123_456),
            );
            let parsed = with_context(ctx, || parse(text, false, false)).unwrap();
            assert_eq!(
                (parsed.fold, parsed.tz),
                (fold, Some(ParsedTz::Local)),
                "{text}"
            );
        }
    }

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
    fn century_window() {
        // "74": 2074 is at least 2023 + 50, so a parser of 2023 reads 1974; of 2025, 2074.
        assert_eq!(convertyear(&big(74), false, 2023).unwrap(), big(1974));
        assert_eq!(convertyear(&big(74), false, 2025).unwrap(), big(2074));
        assert_eq!(
            convertyear(&big(-1), false, 2025).unwrap_err().kind,
            Kind::AssertionError
        );
    }
}
