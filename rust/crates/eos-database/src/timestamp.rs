//! `DatabaseTimestamp`, the sentinels `UNBOUND_START` and `UNBOUND_END` and
//! `UNBOUND_WINDOW` of `akkudoktoreos/core/databaseabc.py`.
//!
//! Both classes derive from `str`, and Python picks the comparison by the left operand:
//! a sentinel on the left compares by its own methods (`_is_start`), a timestamp on the
//! left compares as `str` with the text of the sentinel (`"UNBOUND_START"`,
//! `"UNBOUND_END"`), because `_DatabaseTimestampUnbound` is no subclass of
//! `DatabaseTimestamp` and Python does not try the reflected method first. So
//! `ts < UNBOUND_END` holds for every timestamp of a 4-digit year (`"2" < "U"`), and so
//! does `ts <= UNBOUND_START`. Equality and hashing are those of the text.

use std::cmp::Ordering;

use eos_time::datetime::{DateTime, DtClass, Units};
use eos_time::datetimeutil::{Formatted, Input, to_datetime};
use eos_time::error::{Kind, PyError, PyResult};
use eos_time::timedelta::Num;
use eos_time::tz::TzArg;

/// `DatabaseTimestampType`: a `DatabaseTimestamp` or one of the two sentinels.
///
/// `==` and the hash are those of the text, as for Python's `str`:
/// `DatabaseTimestamp("UNBOUND_START") == UNBOUND_START`, and both are one member of a
/// set. Where Python asks `is UNBOUND_START`, ask [`Timestamp::is_start`].
#[derive(Debug, Clone)]
pub enum Timestamp {
    /// A `DatabaseTimestamp`: any text (a key read back is any UTF-8 text).
    At(String),
    /// `UNBOUND_START`, text `"UNBOUND_START"`.
    Start,
    /// `UNBOUND_END`, text `"UNBOUND_END"`.
    End,
}

impl PartialEq for Timestamp {
    fn eq(&self, other: &Self) -> bool {
        self.text() == other.text()
    }
}

impl Eq for Timestamp {}

impl std::hash::Hash for Timestamp {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.text().hash(state);
    }
}

/// `UNBOUND_START`.
pub const UNBOUND_START: Timestamp = Timestamp::Start;
/// `UNBOUND_END`.
pub const UNBOUND_END: Timestamp = Timestamp::End;

/// A comparison operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    /// `<`.
    Lt,
    /// `<=`.
    Le,
    /// `>`.
    Gt,
    /// `>=`.
    Ge,
}

impl Timestamp {
    /// A `DatabaseTimestamp` of a text.
    pub fn at(text: impl Into<String>) -> Self {
        Self::At(text.into())
    }

    /// `str(self)`.
    pub fn text(&self) -> &str {
        match self {
            Self::At(text) => text,
            Self::Start => "UNBOUND_START",
            Self::End => "UNBOUND_END",
        }
    }

    /// `repr(self)`: the quoted text of a timestamp (`str.__repr__`), the name of a
    /// sentinel.
    pub fn repr(&self) -> String {
        match self {
            Self::At(text) => eos_time::pystr::repr(text),
            Self::Start => "UNBOUND_START".to_owned(),
            Self::End => "UNBOUND_END".to_owned(),
        }
    }

    /// `self is UNBOUND_START`: the sentinel itself, not a timestamp of its text.
    pub fn is_start(&self) -> bool {
        matches!(self, Self::Start)
    }

    /// `self is UNBOUND_END`: the sentinel itself, not a timestamp of its text.
    pub fn is_end(&self) -> bool {
        matches!(self, Self::End)
    }

    /// Whether it is one of the two sentinels.
    pub fn is_unbound(&self) -> bool {
        !matches!(self, Self::At(_))
    }

    /// Python's `self <op> other`.
    pub fn cmp_op(&self, op: Op, other: &Self) -> bool {
        match self {
            Self::At(text) => {
                let ordering = text.as_str().cmp(other.text());
                match op {
                    Op::Lt => ordering == Ordering::Less,
                    Op::Le => ordering != Ordering::Greater,
                    Op::Gt => ordering == Ordering::Greater,
                    Op::Ge => ordering != Ordering::Less,
                }
            }
            sentinel => sentinel.unbound_op(op, other.is_unbound().then_some(other)),
        }
    }

    /// The methods of `_DatabaseTimestampUnbound` with `other` a sentinel or not.
    fn unbound_op(&self, op: Op, other: Option<&Self>) -> bool {
        let is_start = matches!(self, Self::Start);
        match other {
            Some(other) => {
                let other_start = matches!(other, Self::Start);
                let same = self == other;
                match op {
                    Op::Lt => is_start && !other_start,
                    Op::Le => is_start || same,
                    Op::Gt => !is_start && other_start,
                    Op::Ge => !is_start || same,
                }
            }
            None => match op {
                Op::Lt | Op::Le => is_start,
                Op::Gt | Op::Ge => !is_start,
            },
        }
    }

    /// `self < other`.
    pub fn lt(&self, other: &Self) -> bool {
        self.cmp_op(Op::Lt, other)
    }

    /// `self <= other`.
    pub fn le(&self, other: &Self) -> bool {
        self.cmp_op(Op::Le, other)
    }

    /// `self > other`.
    pub fn gt(&self, other: &Self) -> bool {
        self.cmp_op(Op::Gt, other)
    }

    /// `self >= other`.
    pub fn ge(&self, other: &Self) -> bool {
        self.cmp_op(Op::Ge, other)
    }

    /// `key <op> self` with `key` a `bytes` key of LMDB: `bytes` does not compare with
    /// `str`, so Python calls the reflected method of a sentinel, and raises `TypeError`
    /// for a timestamp.
    ///
    /// # Errors
    ///
    /// `TypeError: '<' not supported between instances of 'bytes' and
    /// 'DatabaseTimestamp'` for a timestamp.
    pub fn bytes_op(key: &[u8], op: Op, other: &Self) -> PyResult<bool> {
        let _ = key;
        let reflected = match op {
            Op::Lt => Op::Gt,
            Op::Le => Op::Ge,
            Op::Gt => Op::Lt,
            Op::Ge => Op::Le,
        };
        match other {
            Self::At(_) => {
                let symbol = match op {
                    Op::Lt => "<",
                    Op::Le => "<=",
                    Op::Gt => ">",
                    Op::Ge => ">=",
                };
                Err(PyError::type_error(format!(
                    "'{symbol}' not supported between instances of 'bytes' and \
                     'DatabaseTimestamp'"
                )))
            }
            sentinel => Ok(sentinel.unbound_op(reflected, None)),
        }
    }

    /// `_db_key_from_timestamp`: `dt.encode("utf-8")`.
    pub fn key(&self) -> Vec<u8> {
        self.text().as_bytes().to_vec()
    }

    /// `_db_key_to_timestamp`: `DatabaseTimestamp(dbkey.decode("utf-8"))`.
    ///
    /// # Errors
    ///
    /// The `UnicodeDecodeError` of a key that is no UTF-8.
    pub fn from_key(key: &[u8]) -> PyResult<Self> {
        decode_utf8(key).map(Self::At)
    }

    /// `DatabaseTimestamp.from_datetime(dt)` (`dt` is `None` for `None`).
    ///
    /// # Errors
    ///
    /// `ValueError: Timezone-aware datetime required` for `None` and for a pendulum
    /// date-time without a pendulum zone, `AttributeError` for a date-time of the
    /// standard library (it has no `tz`), and the errors of `in_timezone("UTC")`.
    pub fn from_datetime(dt: Option<&DateTime>) -> PyResult<Self> {
        let Some(dt) = dt else {
            return Err(PyError::value("Timezone-aware datetime required"));
        };
        if dt.class == DtClass::Stdlib {
            return Err(PyError::new(
                Kind::AttributeError,
                "'datetime.datetime' object has no attribute 'tz'",
            ));
        }
        if dt.timezone().is_none() {
            return Err(PyError::value("Timezone-aware datetime required"));
        }
        let utc = dt.in_timezone(&TzArg::Name("UTC".to_owned()))?;
        let n = utc.n;
        Ok(Self::At(format!(
            "{:04}{:02}{:02}T{:02}{:02}{:02}Z",
            n.year, n.month, n.day, n.hour, n.minute, n.second
        )))
    }

    /// `DatabaseTimestamp.to_datetime(self)`: `to_datetime(self, in_timezone="UTC")`.
    ///
    /// # Errors
    ///
    /// The errors of `to_datetime` for a text it cannot parse (the sentinels among them).
    pub fn to_datetime(&self) -> PyResult<DateTime> {
        match to_datetime(
            &Input::Str(self.text().to_owned()),
            &Input::None,
            &Input::Str("UTC".to_owned()),
            false,
            false,
        )? {
            Formatted::Value(dt) => Ok(dt),
            Formatted::Text(_) => unreachable_text(),
        }
    }

    /// `_db_timestamp_after`: one second after.
    ///
    /// # Errors
    ///
    /// The errors of `to_datetime`, `add` and `from_datetime`.
    pub fn after(&self) -> PyResult<Self> {
        let target = self.to_datetime()?;
        let later = target.add(&Units {
            seconds: Num::Int(1),
            ..Units::default()
        })?;
        Self::from_datetime(Some(&later))
    }
}

/// `to_datetime` returns text only for `as_string`, which is not given.
fn unreachable_text<T>() -> PyResult<T> {
    Err(PyError::new(
        Kind::RuntimeError,
        "to_datetime returned text without as_string",
    ))
}

/// `bytes.decode("utf-8")` with CPython's `UnicodeDecodeError`.
///
/// # Errors
///
/// `UnicodeDecodeError` of the first invalid sequence; a lone surrogate (valid in
/// Python with `surrogatepass` only) is invalid here as in Python's strict decoding.
pub fn decode_utf8(bytes: &[u8]) -> PyResult<String> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Ok(text.to_owned()),
        Err(error) => {
            let position = error.valid_up_to();
            let rest = &bytes[position..];
            let (end, reason) = match error.error_len() {
                None => (bytes.len(), "unexpected end of data"),
                Some(_) if matches!(rest[0], 0x80..=0xc1 | 0xf5..=0xff) => {
                    (position + 1, "invalid start byte")
                }
                Some(length) => (position + length, "invalid continuation byte"),
            };
            let place = if end == position + 1 {
                format!("byte 0x{:02x} in position {position}", rest[0])
            } else {
                format!("bytes in position {position}-{}", end - 1)
            };
            Err(PyError::new(
                Kind::UnicodeDecodeError,
                format!("'utf-8' codec can't decode {place}: {reason}"),
            ))
        }
    }
}

/// `bisect.bisect_left(a, x)` over timestamps.
pub fn bisect_left(a: &[Timestamp], x: &Timestamp) -> usize {
    let (mut lo, mut hi) = (0, a.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if a[mid].lt(x) {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// `bisect.bisect_right(a, x)` over timestamps.
pub fn bisect_right(a: &[Timestamp], x: &Timestamp) -> usize {
    let (mut lo, mut hi) = (0, a.len());
    while lo < hi {
        let mid = (lo + hi) / 2;
        if x.lt(&a[mid]) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// `UNBOUND_WINDOW` beside `None` and a duration: `DatabaseTimeWindowType`.
#[derive(Debug, Clone)]
pub enum TimeWindow {
    /// `None`: not given.
    None,
    /// `UNBOUND_WINDOW`: an infinite duration.
    Unbound,
    /// A duration.
    Duration(Box<eos_time::duration::Duration>),
}
