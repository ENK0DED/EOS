//! The date and date-time parser of pydantic-core 2.50.5: speedate 0.18.0 (MIT, Samuel
//! Colvin, see `NOTICE`), ported by hand with the configuration pydantic-core passes for
//! the models of EOS.
//!
//! What is ported: `Date::parse_bytes_with_config` (`date.rs`), `DateTime::
//! parse_bytes_with_config`, `from_timestamp_with_config` and `from_float_with_config`
//! (`datetime.rs`), the time and zone part of `Time::parse_bytes_offset` (`time.rs`),
//! `float_parse_bytes` (`numbers.rs`), `timestamp_to_seconds_micros` (`util.rs`), the
//! `Display` of a date, a time, a date-time and a duration (as `text()` where it can
//! panic), and `Duration::new`. The configuration is fixed: the timestamp unit `Infer` (no
//! model of EOS sets `val_temporal_unit`), `unix_timestamp_offset=Some(0)` (pydantic-core
//! gives every number a zone of UTC) and, for text, the `microseconds_precision`
//! `truncate` (pydantic-core's default; a seventh fraction digit is dropped). The parsing
//! of a standalone time of day and of a duration is not ported: no annotation of EOS
//! parses them with speedate.

use std::fmt;

/// Above this a timestamp counts as milliseconds (`MS_WATERSHED`).
const MS_WATERSHED: i64 = 20_000_000_000;
/// 9999-12-31T23:59:59 as a unix timestamp (`UNIX_9999`).
const UNIX_9999: i64 = 253_402_300_799;
/// 0000-01-01T00:00:00 as a unix timestamp (`UNIX_0000`).
const UNIX_0000: i64 = -62_167_219_200;

/// `speedate::ParseError`: its documentation is the text of pydantic-core's errors
/// (`get_documentation`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    /// `TooShort`.
    TooShort,
    /// `ExtraCharacters`.
    ExtraCharacters,
    /// `InvalidCharDateTimeSep`.
    InvalidCharDateTimeSep,
    /// `InvalidCharDateSep`.
    InvalidCharDateSep,
    /// `DateNotExact`.
    DateNotExact,
    /// `InvalidCharYear`.
    InvalidCharYear,
    /// `InvalidCharMonth`.
    InvalidCharMonth,
    /// `InvalidCharDay`.
    InvalidCharDay,
    /// `InvalidCharTimeSep`.
    InvalidCharTimeSep,
    /// `InvalidCharHour`.
    InvalidCharHour,
    /// `InvalidCharMinute`.
    InvalidCharMinute,
    /// `InvalidCharSecond`.
    InvalidCharSecond,
    /// `InvalidCharTzSign`.
    InvalidCharTzSign,
    /// `InvalidCharTzHour`.
    InvalidCharTzHour,
    /// `InvalidCharTzMinute`.
    InvalidCharTzMinute,
    /// `OutOfRangeTzMinute`.
    OutOfRangeTzMinute,
    /// `OutOfRangeTz`.
    OutOfRangeTz,
    /// `OutOfRangeMonth`.
    OutOfRangeMonth,
    /// `OutOfRangeDay`.
    OutOfRangeDay,
    /// `OutOfRangeHour`.
    OutOfRangeHour,
    /// `OutOfRangeMinute`.
    OutOfRangeMinute,
    /// `OutOfRangeSecond`.
    OutOfRangeSecond,
    /// `SecondFractionMissing`.
    SecondFractionMissing,
    /// `DateTooSmall`.
    DateTooSmall,
    /// `DateTooLarge`.
    DateTooLarge,
    /// `TimeTooLarge`.
    TimeTooLarge,
}

impl ParseError {
    /// The doc comment of the variant, which pydantic-core puts into `{error}`.
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::TooShort => "input is too short",
            Self::ExtraCharacters => "unexpected extra characters at the end of the input",
            Self::InvalidCharDateTimeSep => {
                "invalid datetime separator, expected `T`, `t`, `_` or space"
            }
            Self::InvalidCharDateSep => "invalid date separator, expected `-`",
            Self::DateNotExact => "Timestamp is not an exact date",
            Self::InvalidCharYear => "invalid character in year",
            Self::InvalidCharMonth => "invalid character in month",
            Self::InvalidCharDay => "invalid character in day",
            Self::InvalidCharTimeSep => "invalid time separator, expected `:`",
            Self::InvalidCharHour => "invalid character in hour",
            Self::InvalidCharMinute => "invalid character in minute",
            Self::InvalidCharSecond => "invalid character in second",
            Self::InvalidCharTzSign => "invalid timezone sign",
            Self::InvalidCharTzHour => "invalid timezone hour",
            Self::InvalidCharTzMinute => "invalid timezone minute",
            Self::OutOfRangeTzMinute => "timezone minute value is outside expected range of 0-59",
            Self::OutOfRangeTz => "timezone offset must be less than 24 hours",
            Self::OutOfRangeMonth => "month value is outside expected range of 1-12",
            Self::OutOfRangeDay => "day value is outside expected range",
            Self::OutOfRangeHour => "hour value is outside expected range of 0-23",
            Self::OutOfRangeMinute => "minute value is outside expected range of 0-59",
            Self::OutOfRangeSecond => "second value is outside expected range of 0-59",
            Self::SecondFractionMissing => "second fraction digits missing after `.`",
            Self::DateTooSmall => "dates before 0000 are not supported as unix timestamps",
            Self::DateTooLarge => "dates after 9999 are not supported as unix timestamps",
            Self::TimeTooLarge => "numeric times may not exceed 86,399 seconds",
        }
    }
}

/// `speedate::Date`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Date {
    /// Year, 0 to 9999.
    pub year: u16,
    /// Month.
    pub month: u8,
    /// Day.
    pub day: u8,
}

/// `speedate::Time` of a date-time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Time {
    /// Hour.
    pub hour: u8,
    /// Minute.
    pub minute: u8,
    /// Second.
    pub second: u8,
    /// Microsecond.
    pub microsecond: u32,
    /// Offset in seconds, `None` for a naive value.
    pub tz_offset: Option<i32>,
}

/// `speedate::DateTime`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DateTime {
    /// The date.
    pub date: Date,
    /// The time.
    pub time: Time,
}

/// `display_num_buf`: `value` as `num` digits into `buf` from `start`. A wider field
/// keeps the last digits (`value / 10^k % 10`); a field of two digits takes its first
/// byte as `b'0' + (value / 10) as u8`, which wraps (pydantic-core is built in release
/// mode): 100 hours give `:0`, 596523 hours give `43`, and 833 hours a byte that is not
/// ASCII ([`DisplayPanic`]).
fn display_num_buf(num: usize, start: usize, value: u32, buf: &mut [u8]) {
    let mut place = 1_u32;
    for i in (0..num).rev() {
        let digit = value / place;
        // speedate's `as u8` casts; the truncation of `digit` is the wrapping above.
        #[allow(clippy::cast_possible_truncation)]
        let byte = if i + 1 == num {
            b'0' + (value % 10) as u8
        } else if num <= 2 {
            b'0'.wrapping_add(digit as u8)
        } else {
            b'0' + (digit % 10) as u8
        };
        if let Some(slot) = buf.get_mut(start + i) {
            *slot = byte;
        }
        place = place.saturating_mul(10);
    }
}

/// The panic of `core::str::from_utf8(&buf[..]).unwrap()` in speedate's `Display` when
/// a field of two digits wrapped past ASCII (an offset of 833 hours,
/// `FixedTimezone(3_000_000)`): pydantic-core raises it as `pyo3_runtime.PanicException`,
/// a `BaseException`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayPanic {
    /// The message of the panic: ``called `Result::unwrap()` on an `Err` value:
    /// Utf8Error { valid_up_to: 1, error_len: Some(1) }``.
    pub message: String,
}

/// `core::str::from_utf8(buf).unwrap()`.
fn buf_text(buf: &[u8]) -> Result<String, DisplayPanic> {
    std::str::from_utf8(buf)
        .map(str::to_owned)
        .map_err(|error| DisplayPanic {
            message: format!("called `Result::unwrap()` on an `Err` value: {error:?}"),
        })
}

impl Date {
    /// speedate's `Display`: `YYYY-MM-DD`.
    ///
    /// # Errors
    ///
    /// The panic of a field that is not ASCII.
    pub fn text(&self) -> Result<String, DisplayPanic> {
        let mut buf = *b"0000-00-00";
        display_num_buf(4, 0, u32::from(self.year), &mut buf);
        display_num_buf(2, 5, u32::from(self.month), &mut buf);
        display_num_buf(2, 8, u32::from(self.day), &mut buf);
        buf_text(&buf)
    }
}

impl Time {
    /// speedate's `Display`: `HH:MM:SS[.ffffff]` and the offset as `Z` or `±HH:MM`, its
    /// seconds dropped (minutes and hours truncate to zero).
    ///
    /// # Errors
    ///
    /// The panic of a field that is not ASCII.
    pub fn text(&self) -> Result<String, DisplayPanic> {
        let mut text = if self.microsecond != 0 {
            let mut buf = *b"00:00:00.000000";
            display_num_buf(2, 0, u32::from(self.hour), &mut buf);
            display_num_buf(2, 3, u32::from(self.minute), &mut buf);
            display_num_buf(2, 6, u32::from(self.second), &mut buf);
            display_num_buf(6, 9, self.microsecond, &mut buf);
            buf_text(&buf)?
        } else {
            let mut buf = *b"00:00:00";
            display_num_buf(2, 0, u32::from(self.hour), &mut buf);
            display_num_buf(2, 3, u32::from(self.minute), &mut buf);
            display_num_buf(2, 6, u32::from(self.second), &mut buf);
            buf_text(&buf)?
        };
        if let Some(tz_offset) = self.tz_offset {
            if tz_offset == 0 {
                text.push('Z');
            } else {
                let total_minutes = tz_offset / 60;
                let hours = total_minutes / 60;
                let minutes = total_minutes % 60;
                let mut buf = *b"+00:00";
                if tz_offset < 0 {
                    buf[0] = b'-';
                }
                display_num_buf(2, 1, hours.unsigned_abs(), &mut buf);
                display_num_buf(2, 4, minutes.unsigned_abs(), &mut buf);
                text.push_str(&buf_text(&buf)?);
            }
        }
        Ok(text)
    }
}

impl DateTime {
    /// speedate's `Display`: the date, `T` and the time.
    ///
    /// # Errors
    ///
    /// The panic of a field that is not ASCII.
    pub fn text(&self) -> Result<String, DisplayPanic> {
        Ok(format!("{}T{}", self.date.text()?, self.time.text()?))
    }
}

fn digit(bytes: &[u8], index: usize, error: ParseError) -> Result<u8, ParseError> {
    match bytes.get(index) {
        Some(c) if c.is_ascii_digit() => Ok(c - b'0'),
        _ => Err(error),
    }
}

fn is_leap_year(year: u16) -> bool {
    if year.is_multiple_of(100) {
        year.is_multiple_of(400)
    } else {
        year.is_multiple_of(4)
    }
}

fn intervening_leap_years(delta_years: i64) -> i64 {
    if delta_years == 0 {
        0
    } else {
        (delta_years - 1) / 4 - (delta_years - 1) / 100 + (delta_years - 1) / 400 + 1
    }
}

/// `leap_year_month_day` and `common_year_month_day`.
fn month_day(day: i16, leap: bool) -> (u8, u8) {
    let extra = i16::from(leap);
    let starts: [i16; 12] = [
        0,
        31,
        59 + extra,
        90 + extra,
        120 + extra,
        151 + extra,
        181 + extra,
        212 + extra,
        243 + extra,
        273 + extra,
        304 + extra,
        334 + extra,
    ];
    let mut month = 12;
    for (index, start) in starts.iter().enumerate().skip(1) {
        if day <= *start {
            month = index;
            break;
        }
    }
    let start = starts[month - 1];
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    (month as u8, (day - start) as u8)
}

impl Date {
    /// `Date::parse_bytes_partial`: the first ten bytes `YYYY-MM-DD`.
    fn parse_partial(bytes: &[u8]) -> Result<Self, ParseError> {
        if bytes.len() < 10 {
            return Err(ParseError::TooShort);
        }
        let mut year: u16 = 0;
        for index in 0..4 {
            year = year * 10 + u16::from(digit(bytes, index, ParseError::InvalidCharYear)?);
        }
        if bytes[4] != b'-' {
            return Err(ParseError::InvalidCharDateSep);
        }
        let month = digit(bytes, 5, ParseError::InvalidCharMonth)? * 10
            + digit(bytes, 6, ParseError::InvalidCharMonth)?;
        if bytes[7] != b'-' {
            return Err(ParseError::InvalidCharDateSep);
        }
        let day = digit(bytes, 8, ParseError::InvalidCharDay)? * 10
            + digit(bytes, 9, ParseError::InvalidCharDay)?;
        let max_days = match month {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 if is_leap_year(year) => 29,
            2 => 28,
            _ => return Err(ParseError::OutOfRangeMonth),
        };
        if day < 1 || day > max_days {
            return Err(ParseError::OutOfRangeDay);
        }
        Ok(Self { year, month, day })
    }

    /// `Date::parse_bytes_with_config`: RFC 3339 (exactly ten bytes), else an int that
    /// must be the timestamp of a midnight.
    ///
    /// # Errors
    ///
    /// The error of the RFC 3339 parser, or of the timestamp.
    pub fn parse_bytes(bytes: &[u8]) -> Result<Self, ParseError> {
        let rfc3339 = Self::parse_partial(bytes).and_then(|date| {
            if bytes.len() > 10 {
                Err(ParseError::ExtraCharacters)
            } else {
                Ok(date)
            }
        });
        match rfc3339 {
            Ok(date) => Ok(date),
            Err(error) => match int_parse_bytes(bytes) {
                Ok(int) => {
                    let (seconds, microseconds) = timestamp_to_seconds_micros(int)?;
                    let (date, remaining) = Self::from_timestamp_calc(seconds)?;
                    if remaining != 0 || microseconds != 0 {
                        return Err(ParseError::DateNotExact);
                    }
                    Ok(date)
                }
                Err(_) => Err(error),
            },
        }
    }

    /// `Date::from_timestamp_calc`: the date and the seconds into its day.
    fn from_timestamp_calc(timestamp_second: i64) -> Result<(Self, u32), ParseError> {
        if timestamp_second < UNIX_0000 {
            return Err(ParseError::DateTooSmall);
        }
        if timestamp_second > UNIX_9999 {
            return Err(ParseError::DateTooLarge);
        }
        let seconds_diff = timestamp_second - UNIX_0000;
        let delta_days = seconds_diff / 86_400;
        let delta_years = delta_days / 365;
        let leap_years = intervening_leap_years(delta_years);
        #[allow(clippy::cast_possible_truncation)]
        let mut ordinal_day = (delta_days % 365 - leap_years + 1) as i16;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let mut year = delta_years as u16;
        let mut leap = is_leap_year(year);
        while ordinal_day < 1 {
            year -= 1;
            leap = is_leap_year(year);
            ordinal_day += if leap { 366 } else { 365 };
        }
        let (month, day) = month_day(ordinal_day, leap);
        // `rem_euclid` of speedate: the divisor is positive, as Python's `%` computes it.
        #[allow(
            clippy::disallowed_methods,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let remaining = timestamp_second.rem_euclid(86_400) as u32;
        Ok((Self { year, month, day }, remaining))
    }
}

/// `PureTime::parse` and the zone of `Time::parse_bytes_offset` from byte `offset`, with
/// the precision `truncate`.
fn parse_time(bytes: &[u8], offset: usize) -> Result<Time, ParseError> {
    if bytes.len() - offset < 5 {
        return Err(ParseError::TooShort);
    }
    let hour = digit(bytes, offset, ParseError::InvalidCharHour)? * 10
        + digit(bytes, offset + 1, ParseError::InvalidCharHour)?;
    if bytes[offset + 2] != b':' {
        return Err(ParseError::InvalidCharTimeSep);
    }
    let minute = digit(bytes, offset + 3, ParseError::InvalidCharMinute)? * 10
        + digit(bytes, offset + 4, ParseError::InvalidCharMinute)?;
    if hour > 23 {
        return Err(ParseError::OutOfRangeHour);
    }
    if minute > 59 {
        return Err(ParseError::OutOfRangeMinute);
    }
    let mut length = 5;
    let (second, microsecond) = if bytes.get(offset + 5) == Some(&b':') {
        let second = digit(bytes, offset + 6, ParseError::InvalidCharSecond)? * 10
            + digit(bytes, offset + 7, ParseError::InvalidCharSecond)?;
        if second > 59 {
            return Err(ParseError::OutOfRangeSecond);
        }
        length = 8;
        let mut microsecond: u32 = 0;
        let separator = bytes.get(offset + 8).copied();
        if separator == Some(b'.') || separator == Some(b',') {
            length = 9;
            let mut count: usize = 0;
            while let Some(c) = bytes.get(offset + length + count) {
                if !c.is_ascii_digit() {
                    break;
                }
                // Digits after the sixth are dropped (`truncate`).
                if count < 6 {
                    microsecond = microsecond * 10 + u32::from(c - b'0');
                }
                count += 1;
            }
            if count == 0 {
                return Err(ParseError::SecondFractionMissing);
            }
            if count < 6 {
                #[allow(clippy::cast_possible_truncation)]
                let missing = (6 - count) as u32;
                microsecond *= 10_u32.pow(missing);
            }
            length += count;
        }
        (second, microsecond)
    } else {
        (0, 0)
    };
    let mut position = offset + length;
    let mut tz_offset = None;
    if let Some(&next) = bytes.get(position) {
        position += 1;
        if next == b'Z' || next == b'z' {
            tz_offset = Some(0);
        } else {
            let sign = match next {
                b'+' => 1,
                b'-' => -1,
                // U+2212 MINUS SIGN, `[226, 136, 146]` in UTF-8.
                226 => {
                    if bytes.get(position) != Some(&136) || bytes.get(position + 1) != Some(&146) {
                        return Err(ParseError::InvalidCharTzSign);
                    }
                    position += 2;
                    -1
                }
                _ => return Err(ParseError::InvalidCharTzSign),
            };
            let h1 = i32::from(digit(bytes, position, ParseError::InvalidCharTzHour)?);
            let h2 = i32::from(digit(bytes, position + 1, ParseError::InvalidCharTzHour)?);
            let m1 = match bytes.get(position + 2) {
                Some(b':') => {
                    position += 3;
                    i32::from(digit(bytes, position, ParseError::InvalidCharTzMinute)?)
                }
                Some(c) if c.is_ascii_digit() => {
                    position += 2;
                    i32::from(c - b'0')
                }
                _ => return Err(ParseError::InvalidCharTzMinute),
            };
            let m2 = i32::from(digit(bytes, position + 1, ParseError::InvalidCharTzMinute)?);
            let minute_seconds = m1 * 600 + m2 * 60;
            if minute_seconds >= 3600 {
                return Err(ParseError::OutOfRangeTzMinute);
            }
            let offset_value = sign * (h1 * 36000 + h2 * 3600 + minute_seconds);
            if offset_value.abs() >= 24 * 3600 {
                return Err(ParseError::OutOfRangeTz);
            }
            tz_offset = Some(offset_value);
            position += 2;
        }
    }
    if bytes.len() > position {
        return Err(ParseError::ExtraCharacters);
    }
    Ok(Time {
        hour,
        minute,
        second,
        microsecond,
        tz_offset,
    })
}

/// `int_parse_bytes_internal`: an optional sign and digits, or where it failed.
fn int_parse_bytes(bytes: &[u8]) -> Result<i64, IntParseError> {
    let (negative, first, rest) = match bytes {
        [b'-', first, rest @ ..] => (true, *first, rest),
        [b'+', first, rest @ ..] | [first, rest @ ..] => (false, *first, rest),
        [] => return Err(IntParseError::Empty),
    };
    let value = |digit: u8| -> Result<u64, IntParseError> {
        let decoded = digit.wrapping_sub(b'0');
        if decoded > 9 {
            return Err(IntParseError::InvalidDigit(digit));
        }
        Ok(u64::from(decoded))
    };
    let mut int = value(first)?;
    let (short, long) = rest.split_at_checked(18).unwrap_or((rest, &[]));
    for &digit in short {
        int = int.wrapping_mul(10).wrapping_add(value(digit)?);
    }
    for &digit in long {
        let digit = value(digit)?;
        int = int
            .checked_mul(10)
            .and_then(|i| i.checked_add(digit))
            .ok_or(IntParseError::Overflow)?;
    }
    if negative {
        if int > i64::MIN.unsigned_abs() {
            return Err(IntParseError::Overflow);
        }
        Ok(int.wrapping_neg().cast_signed())
    } else {
        if int > i64::MAX.unsigned_abs() {
            return Err(IntParseError::Overflow);
        }
        Ok(int.cast_signed())
    }
}

/// `IntParseError`.
enum IntParseError {
    InvalidDigit(u8),
    Overflow,
    Empty,
}

/// `IntFloat`.
enum IntFloat {
    Int(i64),
    Float(f64),
    Err,
}

/// `float_parse_bytes`: an int, else (where the int parser stopped at a `.`, or
/// overflowed and the text has a `.`) a float of lexical's `STANDARD` format.
fn float_parse_bytes(bytes: &[u8]) -> IntFloat {
    match int_parse_bytes(bytes) {
        Ok(int) => return IntFloat::Int(int),
        Err(IntParseError::InvalidDigit(b'.')) => {}
        Err(IntParseError::Overflow) if bytes.contains(&b'.') => {}
        Err(_) => return IntFloat::Err,
    }
    lexical_standard(bytes).map_or(IntFloat::Err, IntFloat::Float)
}

/// lexical-parse-float's `STANDARD` format: `[+-]digits[.digits][(e|E)[+-]digits]` with
/// at least one digit before the exponent and digits after it, correctly rounded. The
/// special values (`NaN`, `inf`) start with a letter, which the int parser refuses
/// first, so they never get here.
fn lexical_standard(bytes: &[u8]) -> Option<f64> {
    let mut index = 0;
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        index = 1;
    }
    let count_digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|c| c.is_ascii_digit())
            .count()
    };
    let integer = count_digits(index);
    index += integer;
    let mut fraction = 0;
    if bytes.get(index) == Some(&b'.') {
        index += 1;
        fraction = count_digits(index);
        index += fraction;
    }
    if integer + fraction == 0 {
        return None;
    }
    if matches!(bytes.get(index), Some(b'e' | b'E')) {
        index += 1;
        if matches!(bytes.get(index), Some(b'+' | b'-')) {
            index += 1;
        }
        let exponent = count_digits(index);
        if exponent == 0 {
            return None;
        }
        index += exponent;
    }
    if index != bytes.len() {
        return None;
    }
    // The text is ASCII. Rust's parser rounds correctly as lexical does; it reads the
    // same grammar once a lone `.` has digits on one side.
    let text = std::str::from_utf8(bytes).ok()?;
    text.parse::<f64>().ok()
}

/// `timestamp_to_seconds_micros` with the unit `Infer` (`timestamp_watershed`).
fn timestamp_to_seconds_micros(timestamp: i64) -> Result<(i64, u32), ParseError> {
    let absolute = timestamp.checked_abs().ok_or(ParseError::DateTooSmall)?;
    if absolute <= MS_WATERSHED {
        return Ok((timestamp, 0));
    }
    Ok(milliseconds(timestamp))
}

/// The unit `Millisecond` of `timestamp_to_seconds_micros`.
fn milliseconds(timestamp: i64) -> (i64, u32) {
    let mut seconds = timestamp / 1_000;
    #[allow(clippy::cast_possible_truncation)]
    let mut microseconds = ((timestamp % 1_000) * 1000) as i32;
    if microseconds < 0 {
        seconds -= 1;
        microseconds += 1_000_000;
    }
    (seconds, microseconds.cast_unsigned())
}

/// The unit of a float timestamp (`resolve_float_timestamp_unit` of `Infer`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Unit {
    Second,
    Millisecond,
}

impl DateTime {
    /// `DateTime::parse_bytes_with_config`: RFC 3339, else a number as a timestamp; the
    /// error of RFC 3339 for text that is no number.
    ///
    /// # Errors
    ///
    /// The parse error.
    pub fn parse_bytes(bytes: &[u8]) -> Result<Self, ParseError> {
        match Self::parse_rfc3339(bytes) {
            Ok(dt) => Ok(dt),
            Err(error) => match float_parse_bytes(bytes) {
                IntFloat::Int(int) => Self::from_timestamp(int, 0),
                IntFloat::Float(float) => Self::from_float(float),
                IntFloat::Err => Err(error),
            },
        }
    }

    /// `DateTime::parse_bytes_rfc3339_with_config`.
    fn parse_rfc3339(bytes: &[u8]) -> Result<Self, ParseError> {
        let date = Date::parse_partial(bytes)?;
        if !matches!(bytes.get(10), Some(b'T' | b't' | b' ' | b'_')) {
            return Err(ParseError::InvalidCharDateTimeSep);
        }
        let time = parse_time(bytes, 11)?;
        Ok(Self { date, time })
    }

    /// `DateTime::from_timestamp_with_config` (unit `Infer`, offset 0).
    ///
    /// # Errors
    ///
    /// `DateTooSmall`, `DateTooLarge` or `TimeTooLarge`.
    pub fn from_timestamp(timestamp: i64, microsecond: u32) -> Result<Self, ParseError> {
        let (second, extra) = timestamp_to_seconds_micros(timestamp)?;
        Self::from_seconds(second, microsecond, extra)
    }

    /// `from_timestamp_with_unit` after the unit: seconds and two microsecond parts.
    fn from_seconds(mut second: i64, microsecond: u32, extra: u32) -> Result<Self, ParseError> {
        let mut total = microsecond
            .checked_add(extra)
            .ok_or(ParseError::TimeTooLarge)?;
        if total >= 1_000_000 {
            second = second
                .checked_add(i64::from(total / 1_000_000))
                .ok_or(ParseError::TimeTooLarge)?;
            total %= 1_000_000;
        }
        let (date, time_second) = Date::from_timestamp_calc(second)?;
        // `Time::from_timestamp_with_config`: `total` is below one second here.
        if time_second >= 86_400 {
            return Err(ParseError::TimeTooLarge);
        }
        #[allow(clippy::cast_possible_truncation)]
        let time = Time {
            hour: (time_second / 3600) as u8,
            minute: ((time_second % 3600) / 60) as u8,
            second: (time_second % 60) as u8,
            microsecond: total,
            tz_offset: Some(0),
        };
        Ok(Self { date, time })
    }

    /// `DateTime::from_float_with_config` (unit `Infer`, offset 0): the fraction rounded
    /// to whole microseconds (milliseconds above the watershed), halves away from zero.
    ///
    /// # Errors
    ///
    /// As [`DateTime::from_timestamp`].
    pub fn from_float(timestamp: f64) -> Result<Self, ParseError> {
        #[allow(clippy::cast_precision_loss)]
        let unit = if timestamp.abs() > MS_WATERSHED as f64 {
            Unit::Millisecond
        } else {
            Unit::Second
        };
        let fraction = timestamp - timestamp.floor();
        let scaled = match unit {
            Unit::Millisecond => fraction * 1_000.0,
            Unit::Second => fraction * 1_000_000.0,
        };
        // speedate is Rust: `round()` halves away from zero, `as` saturates (NaN is 0).
        #[allow(
            clippy::disallowed_methods,
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss
        )]
        let microsecond = scaled.round() as u32;
        #[allow(clippy::cast_possible_truncation)]
        let whole = timestamp.floor() as i64;
        let (second, extra) = match unit {
            Unit::Second => (whole, 0),
            Unit::Millisecond => milliseconds(whole),
        };
        Self::from_seconds(second, microsecond, extra)
    }
}

/// `speedate::Duration`: a sign with days, seconds below a day and microseconds below a
/// second.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Duration {
    /// Whether the duration is positive (or zero).
    pub positive: bool,
    /// Days, at most 999,999,999.
    pub day: u32,
    /// Seconds, below 86,400.
    pub second: u32,
    /// Microseconds, below 1,000,000.
    pub microsecond: u32,
}

impl Duration {
    /// `Duration::new`: the normalized duration.
    ///
    /// # Errors
    ///
    /// speedate's `DurationValueTooLarge` and `DurationDaysTooLarge`.
    pub fn new(
        positive: bool,
        day: u32,
        second: u32,
        microsecond: u32,
    ) -> Result<Self, DurationError> {
        let (mut day, mut second, mut microsecond) = (day, second, microsecond);
        if microsecond >= 1_000_000 {
            second = second
                .checked_add(microsecond / 1_000_000)
                .ok_or(DurationError::ValueTooLarge)?;
            microsecond %= 1_000_000;
        }
        if second >= 86_400 {
            day = day
                .checked_add(second / 86_400)
                .ok_or(DurationError::ValueTooLarge)?;
            second %= 86_400;
        }
        if day > 999_999_999 {
            return Err(DurationError::DaysTooLarge);
        }
        Ok(Self {
            positive,
            day,
            second,
            microsecond,
        })
    }
}

/// The errors of speedate's `Duration::new`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DurationError {
    /// `DurationValueTooLarge`.
    ValueTooLarge,
    /// `DurationDaysTooLarge`.
    DaysTooLarge,
}

impl DurationError {
    /// The `Display` of the error (`strum`, `snake_case`), the message of the
    /// `ValueError` pydantic-core raises.
    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Self::ValueTooLarge => "duration_value_too_large",
            Self::DaysTooLarge => "duration_days_too_large",
        }
    }
}

impl fmt::Display for Duration {
    /// `P[nY][nD][T[nH][nM][n[.f]S]]`, years of 365 days, `T0S` for zero.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.positive {
            write!(f, "-")?;
        }
        write!(f, "P")?;
        if self.day != 0 {
            let year = self.day / 365;
            if year != 0 {
                write!(f, "{year}Y")?;
            }
            let day = self.day % 365;
            if day != 0 {
                write!(f, "{day}D")?;
            }
        }
        if self.second != 0 || self.microsecond != 0 {
            let (hour, minute, sec) = (
                self.second / 3600,
                (self.second % 3600) / 60,
                self.second % 60,
            );
            write!(f, "T")?;
            if hour != 0 {
                write!(f, "{hour}H")?;
            }
            if minute != 0 {
                write!(f, "{minute}M")?;
            }
            if sec != 0 || self.microsecond != 0 {
                write!(f, "{sec}")?;
                if self.microsecond != 0 {
                    let fraction = format!("{:06}", self.microsecond);
                    write!(f, ".{}", fraction.trim_end_matches('0'))?;
                }
                write!(f, "S")?;
            }
        }
        if self.second == 0 && self.microsecond == 0 && self.day == 0 {
            write!(f, "T0S")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn floats_follow_the_grammar_of_lexical() {
        for (text, value) in [
            ("1.5", Some(1.5)),
            ("1.", Some(1.0)),
            (".5", Some(0.5)),
            ("-.5", Some(-0.5)),
            ("+1.5e3", Some(1500.0)),
            ("1.e2", Some(100.0)),
            (".", None),
            ("1.5e", None),
            ("1.5x", None),
            ("1.2.3", None),
        ] {
            assert_eq!(lexical_standard(text.as_bytes()), value, "{text}");
        }
    }

    fn offset_text(tz_offset: i32) -> Result<String, DisplayPanic> {
        Time {
            hour: 1,
            minute: 2,
            second: 3,
            microsecond: 40,
            tz_offset: Some(tz_offset),
        }
        .text()
    }

    #[test]
    fn display_drops_the_seconds_of_an_offset() {
        assert_eq!(offset_text(-1830).as_deref(), Ok("01:02:03.000040-00:30"));
    }

    /// pydantic-core 2.50.5 writes `FixedTimezone(360000)` as `+:0:00` and an offset
    /// saturated to `i32::MAX` / `i32::MIN` seconds as `+43:14` / `-43:14`.
    #[test]
    fn two_digit_fields_wrap_as_in_release_builds() {
        assert_eq!(offset_text(360_000).as_deref(), Ok("01:02:03.000040+:0:00"));
        assert_eq!(
            offset_text(i32::MAX).as_deref(),
            Ok("01:02:03.000040+43:14")
        );
        assert_eq!(
            offset_text(i32::MIN).as_deref(),
            Ok("01:02:03.000040-43:14")
        );
    }

    /// `FixedTimezone(3_000_000)` (833 hours) in pydantic-core 2.50.5:
    /// `pyo3_runtime.PanicException: called `Result::unwrap()` on an `Err` value:
    /// Utf8Error { valid_up_to: 1, error_len: Some(1) }`.
    #[test]
    fn a_byte_past_ascii_is_the_panic_of_speedate() {
        assert_eq!(
            offset_text(3_000_000),
            Err(DisplayPanic {
                message: "called `Result::unwrap()` on an `Err` value: Utf8Error { \
                          valid_up_to: 1, error_len: Some(1) }"
                    .into()
            })
        );
    }

    #[test]
    fn durations_fail_as_speedate_does() {
        assert_eq!(
            Duration::new(true, 999_999_999, 86_400, 0),
            Err(DurationError::DaysTooLarge)
        );
        assert_eq!(
            Duration::new(true, 0, u32::MAX, 1_000_000),
            Err(DurationError::ValueTooLarge)
        );
        assert_eq!(
            Duration::new(true, u32::MAX, 86_400, 0),
            Err(DurationError::ValueTooLarge)
        );
    }
}
