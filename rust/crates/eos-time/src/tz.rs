//! Time zone objects: `zoneinfo.ZoneInfo`, pendulum's `Timezone` and `FixedTimezone`,
//! and `datetime.timezone`.
//!
//! Python reference: `pendulum/tz/timezone.py` (`Timezone`, `FixedTimezone`),
//! `pendulum/tz/__init__.py:fixed_timezone`, `pendulum/__init__.py:timezone` and
//! `_safe_timezone`, `pendulum/tz/local_timezone.py`, and `datetime.timezone` of
//! CPython (`Modules/_datetimemodule.c`: `timezone_str`, `timezone_repr`).

use std::sync::Arc;

use crate::context;
use crate::datetime::Naive;
use crate::error::{Kind, PyError, PyResult};
use crate::pyint::BigInt;
use crate::timedelta::{Num, TimeDelta};
use crate::zoneinfo::{TtInfo, ZoneData, local_timestamp};

/// Class of a zone object read from the database.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ZoneClass {
    /// `pendulum.tz.timezone.Timezone` (a `ZoneInfo` subclass).
    Pendulum,
    /// `zoneinfo.ZoneInfo` itself.
    Stdlib,
}

/// A zone of the IANA database.
#[derive(Clone, Debug)]
pub struct Zone {
    /// The key, e.g. `Europe/Berlin`; `None` for pendulum's local zone read with
    /// `Timezone.from_file` (see [`from_file`]).
    pub key: Option<Arc<str>>,
    /// Loaded TZif data.
    pub data: Arc<ZoneData>,
    /// Python class.
    pub class: ZoneClass,
}

/// `pendulum.tz.timezone.FixedTimezone`.
#[derive(Clone, Debug)]
pub struct FixedTz {
    /// Offset in seconds.
    pub offset: i64,
    /// Name (`+01:00` unless given).
    pub name: String,
    /// Identity of the Python object (`is`): every `FixedTimezone(...)` is a new one.
    pub id: u64,
}

impl PartialEq for FixedTz {
    fn eq(&self, other: &Self) -> bool {
        self.offset == other.offset && self.name == other.name
    }
}

impl Eq for FixedTz {}

/// `datetime.timezone`.
#[derive(Clone, Debug)]
pub struct StdTz {
    /// Offset.
    pub offset: TimeDelta,
    /// Explicit name, `None` for the default name.
    pub name: Option<String>,
    /// Identity of the Python object: 0 for the singleton `timezone.utc`, else new.
    pub id: u64,
}

impl PartialEq for StdTz {
    fn eq(&self, other: &Self) -> bool {
        self.offset == other.offset && self.name == other.name
    }
}

impl Eq for StdTz {}

/// `pydantic_core.TzInfo`, the zone pydantic-core puts into the date-times it parses
/// (`src/input/datetime.rs` of pydantic-core 2.50.5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreTz {
    /// Offset in seconds, strictly within one day.
    pub seconds: i32,
    /// Identity of the Python object: 0 for the singleton `TzInfo(0)`, else new.
    pub id: u64,
}

impl CoreTz {
    /// `TzInfo.__str__`: `UTC`, else `+HH:MM` with `:SS` when there are seconds.
    pub fn name(&self) -> String {
        if self.seconds == 0 {
            return "UTC".to_owned();
        }
        let (mins, seconds) = (self.seconds / 60, self.seconds % 60);
        let sign = if self.seconds >= 0 { '+' } else { '-' };
        let mut out = format!("{sign}{:02}:{:02}", (mins / 60).abs(), (mins % 60).abs());
        if seconds != 0 {
            out.push_str(&format!(":{:02}", seconds.abs()));
        }
        out
    }

    /// `TzInfo.__eq__(other)`: equal when `other.utcoffset(None)`, rounded to whole
    /// seconds, is the offset; `None` (`NotImplemented`) when that offset is `None`.
    fn eq_offset(&self, other: &Tz) -> Option<bool> {
        let offset = other.utcoffset(None).ok().flatten()?;
        // pydantic-core is Rust: `offset_seconds.round() as i32`, halves away from zero.
        #[allow(clippy::cast_possible_truncation, clippy::disallowed_methods)]
        let seconds = offset.total_seconds().round() as i32;
        Some(self.seconds == seconds)
    }
}

/// `pydantic_core.TzInfo(seconds)` (`TzInfo::new`: `TzInfo(0)` is a singleton).
///
/// # Errors
///
/// `ValueError` of `TzInfo::try_from` for an offset of a day or more.
pub fn core_tz(seconds: i32) -> PyResult<Tz> {
    if seconds == 0 {
        return Ok(Tz::Core(CoreTz { seconds, id: 0 }));
    }
    if seconds.unsigned_abs() >= 86_400 {
        return Err(PyError::value(format!(
            "TzInfo offset must be strictly between -86400 and 86400 (24 hours) seconds, got {seconds}"
        )));
    }
    Ok(Tz::Core(CoreTz {
        seconds,
        id: new_id(),
    }))
}

/// A new object identity.
pub fn new_id() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// `datetime.timezone(offset, name)` (`new_timezone`: `timezone(timedelta(0))` is the
/// singleton `timezone.utc`). The offset is not checked here.
pub fn std_timezone(offset: TimeDelta, name: Option<String>) -> Tz {
    let id = if name.is_none() && !offset.is_nonzero() {
        0
    } else {
        new_id()
    };
    Tz::Std(StdTz { offset, name, id })
}

/// Any `tzinfo` a date-time of the port can carry.
#[derive(Clone, Debug)]
pub enum Tz {
    /// `ZoneInfo` / pendulum `Timezone`.
    Zone(Zone),
    /// pendulum `FixedTimezone`.
    Fixed(FixedTz),
    /// `datetime.timezone`.
    Std(StdTz),
    /// `pydantic_core.TzInfo`.
    Core(CoreTz),
}

/// `datetime.timezone.utc`.
pub fn std_utc() -> Tz {
    Tz::Std(StdTz {
        offset: TimeDelta::ZERO,
        name: None,
        id: 0,
    })
}

/// Formats an offset like `_datetimemodule.c:format_utcoffset` with separator `sep`.
pub fn format_offset(offset: &TimeDelta, sep: &str) -> String {
    let (sign, off) = if offset.days() < 0 {
        ('-', offset.neg().unwrap_or(TimeDelta::ZERO))
    } else {
        ('+', *offset)
    };
    let total = off.days() * 86400 + off.seconds();
    let (hours, rest) = (total / 3600, total % 3600);
    let (minutes, seconds) = (rest / 60, rest % 60);
    let mut out = format!("{sign}{hours:02}{sep}{minutes:02}");
    if seconds != 0 || off.microseconds() != 0 {
        out.push_str(&format!("{sep}{seconds:02}"));
        if off.microseconds() != 0 {
            out.push_str(&format!(".{:06}", off.microseconds()));
        }
    }
    out
}

/// `call_utcoffset` check: the offset must be strictly within one day.
fn checked(offset: TimeDelta) -> PyResult<TimeDelta> {
    let us = offset.total_microseconds();
    if us <= -86_400_000_000 || us >= 86_400_000_000 {
        return Err(PyError::value(
            "offset must be a timedelta strictly between -timedelta(hours=24) and timedelta(hours=24).",
        ));
    }
    Ok(offset)
}

impl Zone {
    fn ttinfo(&self, dt: &Naive, fold: u8) -> &TtInfo {
        let ts = local_timestamp(dt.year, dt.month, dt.day, dt.hour, dt.minute, dt.second);
        self.data.find_ttinfo(ts, fold, dt.year)
    }
}

impl Tz {
    /// `tzinfo.utcoffset(dt)`; `dt = None` for `datetime.time` objects.
    pub fn utcoffset(&self, dt: Option<(&Naive, u8)>) -> PyResult<Option<TimeDelta>> {
        match self {
            Tz::Zone(z) => {
                let tti = match dt {
                    Some((n, fold)) => Some(z.ttinfo(n, fold)),
                    None => z.data.ttinfo_without_date(),
                };
                tti.map(|t| TimeDelta::from_whole_seconds(t.utcoff).and_then(checked))
                    .transpose()
            }
            Tz::Fixed(f) => Ok(Some(checked(TimeDelta::from_whole_seconds(f.offset)?)?)),
            Tz::Std(s) => Ok(Some(s.offset)),
            Tz::Core(c) => Ok(Some(TimeDelta::from_whole_seconds(i64::from(c.seconds))?)),
        }
    }

    /// `tzinfo.dst(dt)`.
    pub fn dst(&self, dt: Option<(&Naive, u8)>) -> PyResult<Option<TimeDelta>> {
        match self {
            Tz::Zone(z) => {
                let tti = match dt {
                    Some((n, fold)) => Some(z.ttinfo(n, fold)),
                    None => z.data.ttinfo_without_date(),
                };
                tti.map(|t| TimeDelta::from_whole_seconds(t.dstoff).and_then(checked))
                    .transpose()
            }
            Tz::Fixed(_) => Ok(Some(TimeDelta::ZERO)),
            Tz::Std(_) | Tz::Core(_) => Ok(None),
        }
    }

    /// `tzinfo.tzname(dt)`.
    pub fn tzname(&self, dt: Option<(&Naive, u8)>) -> Option<String> {
        match self {
            Tz::Zone(z) => match dt {
                Some((n, fold)) => Some(z.ttinfo(n, fold).tzname.clone()),
                None => z.data.ttinfo_without_date().map(|t| t.tzname.clone()),
            },
            Tz::Fixed(f) => Some(f.name.clone()),
            Tz::Std(s) => Some(s.default_name()),
            Tz::Core(c) => Some(c.name()),
        }
    }

    /// pendulum's `name` property (`Timezone.name` is the key); `None` for other classes.
    pub fn pendulum_name(&self) -> Option<String> {
        match self {
            Tz::Zone(z) if z.class == ZoneClass::Pendulum => z.key.as_deref().map(str::to_owned),
            Tz::Fixed(f) => Some(f.name.clone()),
            _ => None,
        }
    }

    /// Whether this is a zone without key (`Timezone.from_file`).
    pub fn is_keyless(&self) -> bool {
        matches!(self, Tz::Zone(Zone { key: None, .. }))
    }

    /// `isinstance(tz, (Timezone, FixedTimezone))`: pendulum's own classes.
    pub fn is_pendulum(&self) -> bool {
        matches!(
            self,
            Tz::Zone(Zone {
                class: ZoneClass::Pendulum,
                ..
            }) | Tz::Fixed(_)
        )
    }

    /// `str(tz)`.
    ///
    /// # Errors
    ///
    /// `NotImplementedError` for a zone without key: `ZoneInfo.__str__` shows
    /// `Timezone.from_file(<_io.BytesIO object at 0x...>)` with the address of an object,
    /// which differs from process to process.
    pub fn str(&self) -> PyResult<String> {
        match self {
            Tz::Zone(Zone { key: None, .. }) => Err(PyError::new(
                Kind::NotImplementedError,
                "str() of a zone read with Timezone.from_file shows the address of an object",
            )),
            _ => Ok(self.str_for_matching()),
        }
    }

    /// `str(tz)` for code that only tests the text (is it a zone name, is it "UTC", does
    /// it parse): the address in the text of a zone without key reads as `0x0`, which no
    /// such test tells from another.
    pub fn str_for_matching(&self) -> String {
        match self {
            Tz::Zone(z) => match &z.key {
                Some(key) => key.to_string(),
                None => "Timezone.from_file(<_io.BytesIO object at 0x0>)".to_owned(),
            },
            Tz::Fixed(_) => self.repr(),
            Tz::Std(s) => s.default_name(),
            Tz::Core(c) => c.name(),
        }
    }

    /// `repr(tz)`.
    pub fn repr(&self) -> String {
        match self {
            Tz::Zone(z) => {
                // pendulum's `__repr__` formats `self.name`, None for a zone without key.
                let key = z.key.as_deref().unwrap_or("None");
                match z.class {
                    ZoneClass::Pendulum => format!("Timezone('{key}')"),
                    ZoneClass::Stdlib => format!("zoneinfo.ZoneInfo(key='{key}')"),
                }
            }
            Tz::Fixed(f) => {
                let name = if f.name.is_empty() {
                    String::new()
                } else {
                    format!(", name=\"{}\"", f.name)
                };
                format!("FixedTimezone({}{name})", f.offset)
            }
            Tz::Std(s) => {
                if s.offset == TimeDelta::ZERO && s.name.is_none() {
                    "datetime.timezone.utc".to_owned()
                } else {
                    match &s.name {
                        Some(n) => format!(
                            "datetime.timezone({}, {})",
                            s.offset.repr(),
                            crate::pystr::repr(n)
                        ),
                        None => format!("datetime.timezone({})", s.offset.repr()),
                    }
                }
            }
            Tz::Core(c) => format!("TzInfo({})", c.seconds),
        }
    }

    /// `a is b` for tzinfo objects. `ZoneInfo` and `Timezone` keep one instance per
    /// class and key while one is alive (both operands of `is` are), and the process
    /// never clears the caches; `FixedTimezone` and `timezone` objects are compared by
    /// identity ([`FixedTz::id`], [`StdTz::id`]).
    pub fn is(&self, other: &Tz) -> bool {
        match (self, other) {
            (Tz::Zone(a), Tz::Zone(b)) => {
                a.class == b.class && a.key == b.key && Arc::ptr_eq(&a.data, &b.data)
            }
            (Tz::Fixed(a), Tz::Fixed(b)) => a.id == b.id,
            (Tz::Std(a), Tz::Std(b)) => a.id == b.id,
            (Tz::Core(a), Tz::Core(b)) => a.id == b.id,
            _ => false,
        }
    }

    /// `a == b` with the `__eq__` methods of the classes.
    pub fn py_eq(&self, other: &Tz) -> bool {
        match (self, other) {
            (Tz::Zone(a), _) if a.class == ZoneClass::Pendulum => {
                matches!(other, Tz::Zone(b) if b.class == ZoneClass::Pendulum && b.key == a.key)
            }
            (Tz::Fixed(a), _) => matches!(other, Tz::Fixed(b) if b.offset == a.offset),
            (Tz::Std(a), Tz::Std(b)) => a.offset == b.offset,
            // `TzInfo.__eq__`, also reflected: `timezone.__eq__` and `object.__eq__` (of
            // `ZoneInfo`) return `NotImplemented` for a `TzInfo`.
            (Tz::Core(a), _) => a.eq_offset(other).unwrap_or_else(|| self.is(other)),
            (_, Tz::Core(b)) => b.eq_offset(self).unwrap_or_else(|| self.is(other)),
            _ => self.is(other),
        }
    }
}

impl StdTz {
    /// `timezone_str` / `tzname(None)`.
    pub fn default_name(&self) -> String {
        if let Some(n) = &self.name {
            return n.clone();
        }
        if self.offset == TimeDelta::ZERO {
            return "UTC".to_owned();
        }
        format!("UTC{}", format_offset(&self.offset, ":"))
    }
}

/// Loads `Timezone(key)` (pendulum) or `ZoneInfo(key)`.
///
/// pendulum turns `ZoneInfoNotFoundError` into `InvalidTimezone(key)`.
pub fn zone(key: &str, class: ZoneClass) -> PyResult<Tz> {
    let source = context::current().tz_source;
    match crate::tzdb::lookup(&source, key) {
        Ok(data) => Ok(Tz::Zone(Zone {
            key: Some(Arc::from(key)),
            data,
            class,
        })),
        Err(e) if e.kind == Kind::ZoneInfoNotFoundError && class == ZoneClass::Pendulum => {
            Err(PyError::new(Kind::InvalidTimezone, key))
        }
        Err(e) => Err(e),
    }
}

/// `pendulum.UTC`.
pub fn utc() -> Tz {
    zone("UTC", ZoneClass::Pendulum).unwrap_or_else(|_| {
        Tz::Fixed(FixedTz {
            offset: 0,
            name: "+00:00".to_owned(),
            id: new_id(),
        })
    })
}

/// `FixedTimezone(offset, name)`.
pub fn fixed(offset: i64, name: Option<&str>) -> Tz {
    let name = match name {
        Some(n) if !n.is_empty() => n.to_owned(),
        _ => {
            let sign = if offset < 0 { '-' } else { '+' };
            // `minutes = offset / 60` (float), `divmod(abs(int(minutes)), 60)`.
            #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
            let minutes = ((offset as f64) / 60.0).trunc() as i64;
            let m = minutes.abs();
            format!("{sign}{:02}:{:02}", m / 60, m % 60)
        }
    };
    Tz::Fixed(FixedTz {
        offset,
        name,
        id: new_id(),
    })
}

/// `pendulum.tz.fixed_timezone(offset)`: one `FixedTimezone` per offset and process.
///
/// # Errors
///
/// `OverflowError` of `timedelta(seconds=offset)` for offsets beyond 999999999 days.
pub fn fixed_timezone(offset: &BigInt) -> PyResult<Tz> {
    // FixedTimezone.__init__: the name first, `divmod(abs(offset) / 60, 60)`: the true
    // division of ints overflows where the quotient rounds beyond the largest float, which
    // is where its floor does (the limit 2**1024 - 2**970 is an int). No other error for
    // an offset that passes the timedelta. Then `timedelta(seconds=offset)`.
    let (quotient, _) = offset.abs().divmod_i64(60);
    if quotient.to_f64().is_err() {
        return Err(PyError::overflow(
            "integer division result too large for a float",
        ));
    }
    let delta = TimeDelta::from_big_microseconds(&offset.mul_i64(1_000_000))?;
    let secs = delta.days() * 86_400 + delta.seconds();
    Ok(context::current().fixed_zone(secs, || fixed(secs, None)))
}

/// `pendulum.timezone(name)` for a string.
pub fn timezone(name: &str) -> PyResult<Tz> {
    if crate::pystr::lower(name) == "utc" {
        return Ok(utc());
    }
    zone(name, ZoneClass::Pendulum)
}

/// `pendulum.local_timezone()`: the mock, else the zone detected once per process.
///
/// # Errors
///
/// Those of the detection, which pendulum does not cache.
pub fn local_timezone() -> PyResult<Tz> {
    let ctx = context::current();
    if let Some(key) = &ctx.pendulum_local {
        return zone(key, ZoneClass::Pendulum);
    }
    ctx.local_zone(|| unix_timezone(&ctx.environ, std::path::Path::new("/")))
}

/// `Timezone.from_file(open(path, "rb"))`: a pendulum zone without key.
///
/// # Errors
///
/// The `OSError` of `open` and the `ValueError` of `ZoneInfo.from_file` for a file that
/// is no TZif file.
pub fn from_file(path: &std::path::Path) -> PyResult<Tz> {
    let bytes =
        std::fs::read(path).map_err(|e| crate::pystr::os_error(&e, &path.to_string_lossy()))?;
    Ok(Tz::Zone(Zone {
        key: None,
        data: Arc::new(ZoneData::from_tzif(&bytes)?),
        class: ZoneClass::Pendulum,
    }))
}

/// `bytes.strip()`: ASCII white space.
fn strip_ascii(b: &[u8]) -> &[u8] {
    let ws = |c: &u8| matches!(c, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
    let start = b.iter().position(|c| !ws(c)).unwrap_or(b.len());
    let end = b.iter().rposition(|c| !ws(c)).map_or(start, |e| e + 1);
    &b[start..end]
}

/// `pendulum/tz/local_timezone.py:_get_unix_timezone(_root)`; pendulum passes `"/"`.
fn unix_timezone(environ: &context::Environ, root: &std::path::Path) -> PyResult<Tz> {
    let try_zone = |key: &str| -> PyResult<Option<Tz>> {
        match zone(key, ZoneClass::Pendulum) {
            Ok(tz) => Ok(Some(tz)),
            Err(e) if e.kind == Kind::InvalidTimezone => Ok(None),
            Err(e) => Err(e),
        }
    };
    if let Some(tzenv) = environ.tz.as_deref().filter(|t| !t.is_empty()) {
        // _tz_from_env, ValueError suppressed.
        let tzenv = tzenv.strip_prefix(':').unwrap_or(tzenv);
        let found = if std::path::Path::new(tzenv).is_file() {
            from_file(std::path::Path::new(tzenv))
        } else {
            zone(tzenv, ZoneClass::Pendulum)
        };
        match found {
            Ok(tz) => return Ok(tz),
            Err(e) if e.is_value_error() => {}
            Err(e) => return Err(e),
        }
    }
    let etc_timezone = root.join("etc/timezone");
    if etc_timezone.is_file() {
        let data = std::fs::read(&etc_timezone)
            .map_err(|e| crate::pystr::os_error(&e, &etc_timezone.to_string_lossy()))?;
        if !data.starts_with(b"TZif2") {
            let etctz = crate::pystr::decode_utf8(strip_ascii(&data))?;
            let etctz = etctz.split(' ').next().unwrap_or("");
            let etctz = etctz.split('#').next().unwrap_or("");
            return zone(&etctz.replace(' ', "_"), ZoneClass::Pendulum);
        }
    }
    let zone_re = crate::pyre::compile(r#"\s*(TIME)?ZONE\s*=\s*"([^"]+)?""#, false, false)?;
    for filename in ["etc/sysconfig/clock", "etc/conf.d/clock"] {
        let path = root.join(filename);
        if !path.is_file() {
            continue;
        }
        let data = std::fs::read(&path)
            .map_err(|e| crate::pystr::os_error(&e, &path.to_string_lossy()))?;
        let text = crate::pystr::decode_utf8(&data)?;
        for line in crate::pystr::splitlines(&text) {
            let Some(caps) = zone_re
                .captures(&line)
                .filter(|c| c.get(0).is_some_and(|m| m.start() == 0))
            else {
                continue;
            };
            let Some(etctz) = caps.get(2).map(|m| m.as_str().to_owned()) else {
                return Err(PyError::new(
                    Kind::AttributeError,
                    "'NoneType' object has no attribute 'replace'",
                ));
            };
            let etctz = etctz.replace(' ', "_");
            let mut parts: Vec<&str> = etctz.split('/').collect();
            parts.reverse();
            let mut tail: Vec<&str> = Vec::new();
            for part in parts {
                tail.insert(0, part);
                if let Some(tz) = try_zone(&tail.join("/"))? {
                    return Ok(tz);
                }
            }
        }
    }
    let localtime = root.join("etc/localtime");
    let is_link = std::fs::symlink_metadata(&localtime).is_ok_and(|m| m.file_type().is_symlink());
    if localtime.is_file() && is_link {
        // Path.resolve(): the canonical path (a missing target is not a file).
        if let Ok(target) = std::fs::canonicalize(&localtime) {
            let parts: Vec<String> = target
                .components()
                .rev()
                .map(|c| c.as_os_str().to_string_lossy().replace(' ', "_"))
                .collect();
            let mut tail: Vec<String> = Vec::new();
            for part in parts {
                tail.insert(0, part);
                // "/" and the next part join to "//usr": an absolute key, invalid.
                if let Some(tz) = try_zone(&tail.join("/"))? {
                    return Ok(tz);
                }
            }
        }
    }
    for filename in ["etc/localtime", "usr/local/etc/localtime"] {
        let path = root.join(filename);
        if path.is_file() {
            return from_file(&path);
        }
    }
    // warnings.warn("Unable not find any timezone configuration, defaulting to UTC.")
    Ok(utc())
}

/// Argument of `_safe_timezone`.
#[derive(Clone, Debug)]
pub enum TzArg {
    /// `None` or `"local"`.
    Local,
    /// A string.
    Name(String),
    /// A number of hours (`int` or `float`).
    Hours(Num),
    /// An `int` of hours beyond 64 bits.
    BigHours(BigInt),
    /// A tzinfo object.
    Tz(Tz),
}

/// `pendulum._safe_timezone(obj, dt)`.
pub fn safe_timezone(obj: &TzArg, dt: Option<(&Naive, u8)>) -> PyResult<Tz> {
    match obj {
        TzArg::Tz(tz) if tz.is_pendulum() => Ok(tz.clone()),
        TzArg::Local => local_timezone(),
        TzArg::Name(n) if n == "local" => local_timezone(),
        TzArg::Name(n) => timezone(n),
        TzArg::Hours(h) => {
            // `timezone(int(obj * 60 * 60))`.
            let secs = match *h {
                Num::Int(i) => BigInt::from(i).mul_i64(3600),
                Num::Float(f) => BigInt::from_f64(f * 60.0 * 60.0)?,
            };
            fixed_timezone(&secs)
        }
        TzArg::BigHours(h) => fixed_timezone(&h.mul_i64(3600)),
        // A pendulum zone (with or without key) took the first arm.
        TzArg::Tz(Tz::Zone(Zone { key: Some(key), .. })) => timezone(key),
        TzArg::Tz(tz) => {
            if tz.tzname(None).as_deref() == Some("UTC") {
                return Ok(utc());
            }
            let offset = tz.utcoffset(dt)?.unwrap_or(TimeDelta::ZERO);
            // `int(offset.total_seconds())`: within a day, exact.
            #[allow(clippy::cast_possible_truncation)]
            let secs = offset.total_seconds().trunc() as i64;
            fixed_timezone(&BigInt::from(secs))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn detect(tz: Option<&Path>, root: &Path) -> PyResult<Tz> {
        let environ = context::Environ {
            tz: tz.map(|p| p.to_string_lossy().into_owned()),
            tzdir: None,
        };
        unix_timezone(&environ, root)
    }

    #[test]
    fn local_zone_from_file() {
        // pendulum's _get_unix_timezone(_root=root) in CPython 3.13 with these files.
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("eos-time-local-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let berlin = crate::tzdb::bundled_tzif("Europe/Berlin").unwrap();
        for root in ["empty", "zone/etc", "junk/etc", "blocked/etc"] {
            std::fs::create_dir_all(dir.join(root)).unwrap();
        }
        std::fs::write(dir.join("zone/etc/localtime"), berlin).unwrap();
        std::fs::write(dir.join("junk/etc/localtime"), b"not a zone\n").unwrap();
        std::fs::write(dir.join("blocked/etc/localtime"), berlin).unwrap();
        std::fs::write(dir.join("plain"), b"not a zone\n").unwrap();
        std::fs::write(dir.join("berlin"), berlin).unwrap();
        std::fs::write(dir.join("unreadable"), berlin).unwrap();
        let blocked = [dir.join("blocked/etc/localtime"), dir.join("unreadable")];
        for path in &blocked {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o000)).unwrap();
        }
        let readable = std::fs::read(&blocked[0]).is_ok();
        let june = Naive {
            year: 2024,
            month: 6,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            microsecond: 0,
        };
        let shown = |tz: PyResult<Tz>| -> String {
            match tz {
                Ok(tz) => {
                    let offset = tz.utcoffset(Some((&june, 0))).unwrap().unwrap();
                    format!("{} {}", tz.repr(), offset.total_seconds())
                }
                Err(e) => format!("{:?}: {}", e.kind, e.message),
            }
        };
        let berlin_file = dir.join("berlin");
        let colon = format!(":{}", berlin_file.to_string_lossy());
        let results = [
            // A TZ file that is no zone: the ValueError is suppressed, the detection goes on.
            shown(detect(Some(&dir.join("plain")), &dir.join("empty"))),
            shown(detect(Some(&dir.join("plain")), &dir.join("zone"))),
            // A folder is no file: TZ names a zone then, which does not exist.
            shown(detect(Some(&dir), &dir.join("empty"))),
            shown(detect(Some(Path::new(&colon)), &dir.join("empty"))),
            shown(detect(None, &dir.join("zone"))),
            shown(detect(None, &dir.join("junk"))),
        ];
        let denied = [
            shown(detect(Some(&dir.join("unreadable")), &dir.join("empty"))),
            shown(detect(None, &dir.join("blocked"))),
        ];
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(
            results,
            [
                "Timezone('UTC') 0",
                "Timezone('None') 7200",
                "Timezone('UTC') 0",
                "Timezone('None') 7200",
                "Timezone('None') 7200",
                "ValueError: Invalid TZif file: magic not found",
            ]
        );
        if !readable {
            let path = |p: &Path| p.to_string_lossy().into_owned();
            assert_eq!(
                denied,
                [
                    format!(
                        "PermissionError: [Errno 13] Permission denied: '{}'",
                        path(&blocked[1])
                    ),
                    format!(
                        "PermissionError: [Errno 13] Permission denied: '{}'",
                        path(&blocked[0])
                    ),
                ]
            );
        }
    }

    #[test]
    fn keyless_zone() {
        let berlin = Tz::Zone(Zone {
            key: None,
            data: Arc::new(
                ZoneData::from_tzif(crate::tzdb::bundled_tzif("Europe/Berlin").unwrap()).unwrap(),
            ),
            class: ZoneClass::Pendulum,
        });
        let other = Tz::Zone(Zone {
            key: None,
            data: Arc::new(ZoneData::from_tzif(crate::tzdb::bundled_tzif("UTC").unwrap()).unwrap()),
            class: ZoneClass::Pendulum,
        });
        // Timezone.__eq__ compares the keys: two zones without key are equal.
        assert!(berlin.py_eq(&other) && !berlin.is(&other) && berlin.is(&berlin.clone()));
        assert!(!berlin.py_eq(&timezone("Europe/Berlin").unwrap()));
        assert_eq!(berlin.repr(), "Timezone('None')");
        assert_eq!(berlin.pendulum_name(), None);
        assert_eq!(berlin.str().unwrap_err().kind, Kind::NotImplementedError);
    }

    /// `pydantic_core.TzInfo` as pydantic-core 2.50.5 gives it (checked in Python).
    #[test]
    fn core_tz_names_compares_and_keeps_its_identity() {
        for (seconds, name) in [
            (0, "UTC"),
            (5400, "+01:30"),
            (-1800, "-00:30"),
            (3661, "+01:01:01"),
            (-3661, "-01:01:01"),
            (-59, "-00:00:59"),
        ] {
            let tz = core_tz(seconds).unwrap();
            assert_eq!(tz.str().unwrap(), name);
            assert_eq!(tz.tzname(None).as_deref(), Some(name));
            assert_eq!(tz.repr(), format!("TzInfo({seconds})"));
            assert_eq!(tz.dst(None).unwrap(), None);
        }
        assert!(core_tz(86_400).is_err());
        assert!(core_tz(-86_400).is_err());
        let zero = core_tz(0).unwrap();
        assert!(zero.is(&core_tz(0).unwrap()));
        let hour = core_tz(3600).unwrap();
        assert!(!hour.is(&core_tz(3600).unwrap()));
        assert!(hour.py_eq(&core_tz(3600).unwrap()));
        // `TzInfo(0) == timezone.utc` both ways; pendulum's classes say no from their side.
        assert!(zero.py_eq(&std_utc()) && std_utc().py_eq(&zero));
        let one = std_timezone(TimeDelta::from_whole_seconds(3600).unwrap(), None);
        assert!(hour.py_eq(&one) && one.py_eq(&hour));
        let fixed = fixed(0, None);
        assert!(zero.py_eq(&fixed) && !fixed.py_eq(&zero));
    }
}
