//! Time zones as pandas handles them (`timezones.pyx`, `tzconversion.pyx`), on top of the
//! zone objects of `eos-time`.
//!
//! pandas does not ask a `ZoneInfo` for every value. It builds a table of UTC transitions
//! and offsets once per zone (`dst_info`, `get_dst_info`) from the pure-Python twin of
//! the zone, extends it with the yearly transitions of the zone's rule up to 2099, and
//! looks values up in it; only values after the last transition (less 12 hours) go to
//! the `tzinfo` methods. [`Localizer`] converts UTC values to wall time,
//! [`tz_localize_to_utc`] wall times to UTC with pandas' `ambiguous` and `nonexistent`
//! options.

use eos_time::pyint::{floor_div, modulo};
use std::sync::Arc;

use eos_time::datetime::{DtClass, Naive};
use eos_time::timedelta::TimeDelta;
use eos_time::tz::{self, Tz, ZoneClass};
use eos_time::{pystr, zoneinfo::ZoneData};

use crate::dts::Dts;
use crate::error::{PdError, PdResult};
use crate::unit::{NAT, Reso, floor_divmod};

/// `dateutil.tz.tzoffset(name, offset)`: the zone dateutil's parser attaches to a string
/// with a UTC offset other than zero (pandas' `dateutil_parse`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DateutilOffset {
    /// The name in the string (`EST` of `10:00 EST-5`), `None` for a bare offset.
    pub name: Option<String>,
    /// Offset in seconds.
    pub offset: i64,
}

/// A `tzinfo` a pandas value can carry.
#[derive(Clone, Debug)]
pub enum Zone {
    /// `zoneinfo.ZoneInfo`, pendulum `Timezone` and `FixedTimezone`, `datetime.timezone`,
    /// `pydantic_core.TzInfo`.
    ///
    /// pandas has no case for `TzInfo`: it is no UTC for `is_utc` (not even the singleton
    /// `TzInfo(0)`), a fixed offset for `is_fixed_offset`, its own object for
    /// `get_timezone`, and compared with other zones by `TzInfo.__eq__`.
    Py(Tz),
    /// `dateutil.tz.tzoffset`.
    DateutilOffset(DateutilOffset),
}

/// The `tz` argument of pandas functions before `maybe_get_tz`.
#[derive(Clone, Debug)]
pub enum TzArg {
    /// `None`.
    None,
    /// A string: `UTC`, `+01:00`, `UTC-05:00` or a zone key.
    Str(String),
    /// An int: seconds east of UTC.
    Int(i64),
    /// A `tzinfo` object.
    Zone(Zone),
}

/// The result of `get_timezone(tz)`: the key of a `ZoneInfo`, else the object itself.
#[derive(Clone, Debug)]
pub enum TimezoneKey<'a> {
    /// `tz.key`.
    Key(&'a str),
    /// The tzinfo object.
    Object(&'a Zone),
}

impl Zone {
    /// `timezone.utc`.
    pub fn utc() -> Zone {
        Zone::Py(tz::std_utc())
    }

    /// The `eos-time` zone object, `None` for a dateutil offset.
    pub fn as_tz(&self) -> Option<&Tz> {
        match self {
            Zone::Py(tz) => Some(tz),
            Zone::DateutilOffset(_) => None,
        }
    }

    /// `is_utc(tz)`: `timezone.utc` or the cached `ZoneInfo("UTC")`.
    ///
    /// pandas compares `ZoneInfo("UTC")` by identity with the instance it cached the
    /// first time it asked; the port takes every stdlib `ZoneInfo("UTC")` for that one
    /// (a process that never clears the cache of `zoneinfo`).
    pub fn is_utc(&self) -> bool {
        match self {
            Zone::Py(Tz::Std(s)) => s.id == 0,
            Zone::Py(Tz::Zone(z)) => {
                z.class == ZoneClass::Stdlib && z.key.as_deref() == Some("UTC")
            }
            _ => false,
        }
    }

    /// `isinstance(tz, ZoneInfo)` (pendulum's `Timezone` is a subclass).
    pub fn is_zoneinfo(&self) -> bool {
        matches!(self, Zone::Py(Tz::Zone(_)))
    }

    /// `get_timezone(tz)`.
    pub fn timezone_key(&self) -> TimezoneKey<'_> {
        if self.is_utc() {
            return TimezoneKey::Object(self);
        }
        match self {
            Zone::Py(Tz::Zone(z)) => match z.key.as_deref() {
                Some(key) => TimezoneKey::Key(key),
                None => TimezoneKey::Object(self),
            },
            _ => TimezoneKey::Object(self),
        }
    }

    /// `str(tz)`.
    ///
    /// # Errors
    ///
    /// `NotImplementedError` for a zone read from a file (its text shows an address).
    pub fn str(&self) -> PdResult<String> {
        match self {
            Zone::Py(tz) => Ok(tz.str()?),
            Zone::DateutilOffset(_) => Ok(self.repr()),
        }
    }

    /// `repr(tz)`.
    pub fn repr(&self) -> String {
        match self {
            Zone::Py(tz) => tz.repr(),
            Zone::DateutilOffset(o) => {
                let name = o
                    .name
                    .as_deref()
                    .map_or_else(|| "None".to_owned(), pystr::repr);
                format!("tzoffset({name}, {})", o.offset)
            }
        }
    }

    /// `tz.utcoffset(dt)` for an aware `datetime` with the fields `naive` and `fold`.
    ///
    /// # Errors
    ///
    /// The errors of the zone's `utcoffset`.
    pub fn utcoffset(&self, naive: &Naive, fold: u8) -> PdResult<TimeDelta> {
        match self {
            Zone::Py(tz) => Ok(tz
                .utcoffset(Some((naive, fold)))?
                .unwrap_or(TimeDelta::ZERO)),
            Zone::DateutilOffset(o) => Ok(TimeDelta::from_whole_seconds(o.offset)?),
        }
    }

    /// `tz.tzname(dt)`.
    pub fn tzname(&self, naive: &Naive, fold: u8) -> Option<String> {
        match self {
            Zone::Py(tz) => tz.tzname(Some((naive, fold))),
            Zone::DateutilOffset(o) => o.name.clone(),
        }
    }

    /// `tz.dst(dt)`.
    ///
    /// # Errors
    ///
    /// The errors of the zone's `dst`.
    pub fn dst(&self, naive: &Naive, fold: u8) -> PdResult<Option<TimeDelta>> {
        match self {
            Zone::Py(tz) => Ok(tz.dst(Some((naive, fold)))?),
            Zone::DateutilOffset(_) => Ok(Some(TimeDelta::ZERO)),
        }
    }

    /// `tz.fromutc(dt)`: the wall time and fold of the UTC time `utc`.
    ///
    /// # Errors
    ///
    /// `OverflowError("date value out of range")` past the range of `datetime`.
    pub fn fromutc(&self, utc: &Naive) -> PdResult<(Naive, u8)> {
        match self {
            Zone::Py(tz) => {
                let dt = eos_time::datetime::fromutc(tz, utc, DtClass::Stdlib)?;
                Ok((dt.n, dt.fold))
            }
            Zone::DateutilOffset(o) => Ok((utc.add(&TimeDelta::from_whole_seconds(o.offset)?)?, 0)),
        }
    }

    /// The offset of a fixed-offset zone object in seconds, `int(utcoffset(None)
    /// .total_seconds())`, `None` for a `ZoneInfo`.
    fn fixed_seconds(&self) -> Option<i64> {
        match self {
            Zone::Py(Tz::Std(s)) => Some(trunc_seconds(&s.offset)),
            Zone::Py(Tz::Fixed(f)) => Some(f.offset),
            Zone::Py(Tz::Core(c)) => Some(i64::from(c.seconds)),
            Zone::DateutilOffset(o) => Some(o.offset),
            Zone::Py(Tz::Zone(_)) => None,
        }
    }

    fn zone_data(&self) -> Option<(&Arc<ZoneData>, bool)> {
        match self {
            Zone::Py(Tz::Zone(z)) => Some((&z.data, z.key.is_some())),
            _ => None,
        }
    }
}

/// `int(td.total_seconds())`.
fn trunc_seconds(td: &TimeDelta) -> i64 {
    let us = td.total_microseconds();
    i64::try_from(us / 1_000_000).unwrap_or(0)
}

/// `int(s)` of a Python string in base 10 ([`pystr::int`]), for the short texts of the
/// port (a slice of an offset, the digits a directive matched).
///
/// # Errors
///
/// The `ValueError` of `int`, and `NotImplementedError` for a value beyond int64, which
/// those texts do not reach.
pub(crate) fn py_int(s: &str) -> PdResult<i64> {
    pystr::int(s)?.to_i64().ok_or_else(|| {
        PdError::not_implemented(format!(
            "int({}) beyond int64 is not ported",
            pystr::repr(s)
        ))
    })
}

/// `datetime.timezone(offset)`.
fn std_timezone(offset: TimeDelta) -> PdResult<Zone> {
    let us = offset.total_microseconds();
    if us <= -86_400_000_000 || us >= 86_400_000_000 {
        return Err(PdError::value(format!(
            "offset must be a timedelta strictly between -timedelta(hours=24) and timedelta(hours=24), not {}.",
            offset.repr()
        )));
    }
    Ok(Zone::Py(tz::std_timezone(offset, None)))
}

/// A supplied zone object as Python can hold it: `datetime.timezone` and
/// `pydantic_core.TzInfo` refuse an offset of a day or more when they are made, so such a
/// `StdTz` or `CoreTz` gets that `ValueError` here.
///
/// # Errors
///
/// The `ValueError` of `datetime.timezone(offset)` and of `TzInfo(seconds)`.
pub fn checked_zone(zone: &Zone) -> PdResult<Zone> {
    check_zone(zone)?;
    Ok(zone.clone())
}

/// [`checked_zone`] without the copy.
///
/// # Errors
///
/// The `ValueError` of `datetime.timezone(offset)` and of `TzInfo(seconds)`.
pub(crate) fn check_zone(zone: &Zone) -> PdResult<()> {
    match zone {
        Zone::Py(Tz::Std(s)) => {
            std_timezone(s.offset)?;
        }
        Zone::Py(Tz::Core(c)) => {
            tz::core_tz(c.seconds)?;
        }
        _ => {}
    }
    Ok(())
}

/// `timezone(timedelta(hours=hours, minutes=minutes))`.
fn hours_minutes(hours: i64, minutes: i64) -> PdResult<Zone> {
    let us = (i128::from(hours) * 60 + i128::from(minutes)) * 60_000_000;
    std_timezone(TimeDelta::from_microseconds(us)?)
}

/// `maybe_get_tz(tz)`.
///
/// # Errors
///
/// The `ValueError` of `int()` for a malformed offset string, `IndexError` for an empty
/// string, the errors of `ZoneInfo(key)` and of `timezone(...)`, and
/// `NotImplementedError` for `tzlocal()` and `dateutil/...` strings, whose dateutil zone
/// objects the port does not model.
pub fn maybe_get_tz(arg: &TzArg) -> PdResult<Option<Zone>> {
    match arg {
        TzArg::None => Ok(None),
        TzArg::Zone(zone) => Ok(Some(checked_zone(zone)?)),
        TzArg::Int(seconds) => Ok(Some(std_timezone(TimeDelta::from_microseconds(
            i128::from(*seconds) * 1_000_000,
        )?)?)),
        TzArg::Str(s) => {
            let slice = |a: isize, b: isize| pystr::slice(s, Some(a), Some(b));
            if s == "tzlocal()" || s.starts_with("dateutil/") {
                return Err(PdError::not_implemented(format!(
                    "maybe_get_tz({}): dateutil zone objects are not modelled",
                    pystr::repr(s)
                )));
            }
            let Some(first) = s.chars().next() else {
                return Err(PdError::new("IndexError", "string index out of range"));
            };
            if first == '-' || first == '+' {
                let hours = py_int(&slice(0, 3))?;
                let minutes = py_int(&format!("{first}{}", slice(4, 6)))?;
                return Ok(Some(hours_minutes(hours, minutes)?));
            }
            let head = slice(0, 4);
            if head == "UTC-" || head == "UTC+" {
                let hours = py_int(&slice(3, 6))?;
                let sign = slice(3, 4);
                let minutes = py_int(&format!("{sign}{}", slice(7, 9)))?;
                return Ok(Some(hours_minutes(hours, minutes)?));
            }
            if s == "UTC" || s == "utc" {
                return Ok(Some(Zone::utc()));
            }
            Ok(Some(Zone::Py(tz::zone(s, ZoneClass::Stdlib)?)))
        }
    }
}

/// `get_timezone(a) == get_timezone(b)`.
fn timezone_keys_equal(a: &Zone, b: &Zone) -> bool {
    match (a.timezone_key(), b.timezone_key()) {
        (TimezoneKey::Key(x), TimezoneKey::Key(y)) => x == y,
        (TimezoneKey::Object(x), TimezoneKey::Object(y)) => match (x, y) {
            (Zone::Py(p), Zone::Py(q)) => p.py_eq(q),
            (Zone::DateutilOffset(p), Zone::DateutilOffset(q)) => p.offset == q.offset,
            // `tzoffset.__eq__` returns `NotImplemented` for another class, and
            // `TzInfo.__eq__` compares the offsets (whole seconds both).
            (Zone::DateutilOffset(p), Zone::Py(Tz::Core(c)))
            | (Zone::Py(Tz::Core(c)), Zone::DateutilOffset(p)) => i64::from(c.seconds) == p.offset,
            _ => false,
        },
        _ => false,
    }
}

/// `tz_compare(start, end)`: whether pandas takes two zones for the same.
pub fn tz_compare(start: Option<&Zone>, end: Option<&Zone>) -> bool {
    let utc = |z: Option<&Zone>| z.is_some_and(Zone::is_utc);
    if utc(start) {
        return utc(end);
    }
    if utc(end) {
        return false;
    }
    match (start, end) {
        (Some(a), Some(b)) => timezone_keys_equal(a, b),
        (None, None) => true,
        _ => false,
    }
}

// ---------------------------------------------------------------- get_dst_info

/// The transition table of a zone in nanoseconds (`get_dst_info`).
#[derive(Clone, Debug)]
struct DstInfo {
    trans: Vec<i64>,
    deltas: Vec<i64>,
    /// `typ == "zoneinfo"`: look values up; otherwise the zone has one offset.
    zoneinfo: bool,
    has_tz_rule: bool,
}

/// The smallest whole second that is a nanosecond `int64` (`_MIN_TRANS_SECONDS`).
const MIN_TRANS_SECONDS: i64 = -((NAT + 1).unsigned_abs() / 1_000_000_000).cast_signed();

/// `int((EPOCH + timedelta(seconds=ts)).year)`, `None` where that raises.
fn utc_year(ts: i64) -> Option<i64> {
    let (days, _) = floor_divmod(ts, 86_400);
    let (year, _, _) = crate::dts::days_to_ymd(days);
    (1..=9999).contains(&year).then_some(year)
}

/// `(EPOCH + timedelta(seconds=ts)).astimezone(tz).utcoffset()` in whole seconds.
fn probe_offset(zone: &Zone, ts: i64) -> Option<i64> {
    let year = utc_year(ts)?;
    let dts = Dts::from_value(ts, Reso::S);
    let naive = Naive::new(
        year,
        i64::from(dts.month),
        i64::from(dts.day),
        i64::from(dts.hour),
        i64::from(dts.min),
        i64::from(dts.sec),
        0,
    )
    .ok()?;
    let (local, fold) = zone.fromutc(&naive).ok()?;
    zone.utcoffset(&local, fold)
        .ok()
        .map(|td| trunc_seconds(&td))
}

/// `int(seconds) * 1_000_000_000` stored in an int64 array, as `get_dst_info` does.
fn offset_nanos(seconds: i64) -> PdResult<i64> {
    seconds
        .checked_mul(1_000_000_000)
        .ok_or_else(|| PdError::new("OverflowError", "Python int too large to convert to C long"))
}

/// `_get_zoneinfo_trans_and_deltas(tz)` and `get_dst_info(tz)`.
///
/// # Errors
///
/// `OverflowError` for a fixed offset whose nanoseconds do not fit int64 (a pendulum
/// `FixedTimezone` or a dateutil `tzoffset` of more than 9223372036 seconds).
fn dst_info(zone: &Zone) -> PdResult<DstInfo> {
    let Some((data, _)) = zone.zone_data() else {
        let num = offset_nanos(zone.fixed_seconds().unwrap_or(0))?;
        return Ok(DstInfo {
            trans: vec![NAT + 1],
            deltas: vec![num],
            zoneinfo: false,
            has_tz_rule: false,
        });
    };
    let rule = data.rule_after();
    if data.fixed_offset {
        return Ok(DstInfo {
            trans: vec![NAT + 1],
            deltas: vec![offset_nanos(rule.std().utcoff)?],
            zoneinfo: false,
            has_tz_rule: false,
        });
    }
    let mut trans_utc: Vec<i64> = data.transitions_utc().to_vec();
    let mut deltas_seconds: Vec<i64> = data.transition_ttinfos().map(|t| t.utcoff).collect();
    let has_future_dst = rule.dst().is_some();
    if let Some(dst) = rule.dst() {
        let std_offset = rule.std().utcoff;
        let dst_offset = dst.utcoff;
        let (last_hist_ts, last_year) = match trans_utc.last() {
            Some(&last) => (last, utc_year(last).unwrap_or(1970)),
            None => (0, 1970),
        };
        let mut future: Vec<(i64, i64)> = Vec::new();
        for year in last_year..2100 {
            let (start_local, end_local) = rule.transitions(year);
            let start_utc = start_local - std_offset;
            let end_utc = end_local - dst_offset;
            if start_utc > last_hist_ts {
                future.push((start_utc, dst_offset));
            }
            if end_utc > last_hist_ts {
                future.push((end_utc, std_offset));
            }
        }
        future.sort_unstable();
        let valid = future
            .iter()
            .all(|&(ts, delta)| probe_offset(zone, ts + 1) == Some(delta));
        if valid {
            for (ts, delta) in future {
                trans_utc.push(ts);
                deltas_seconds.push(delta);
            }
        }
    }
    let first_offset = data.ttinfo_before().map_or(0, |t| t.utcoff);
    if trans_utc.first().is_some_and(|&t| t < MIN_TRANS_SECONDS) {
        trans_utc.remove(0);
        deltas_seconds.remove(0);
    }
    let mut trans = Vec::with_capacity(trans_utc.len() + 1);
    trans.push(NAT + 1);
    trans.extend(trans_utc.iter().map(|t| t.wrapping_mul(1_000_000_000)));
    let mut deltas = Vec::with_capacity(deltas_seconds.len() + 1);
    deltas.push(first_offset.wrapping_mul(1_000_000_000));
    deltas.extend(deltas_seconds.iter().map(|d| d.wrapping_mul(1_000_000_000)));
    Ok(DstInfo {
        trans,
        deltas,
        zoneinfo: true,
        has_tz_rule: has_future_dst,
    })
}

// ---------------------------------------------------------------- tzinfo API

/// The `datetime` of the fields of a value (`datetime_new`), as `_astimezone` and
/// `_tz_localize_using_tzinfo_api` build it.
fn naive_of(dts: &Dts) -> PdResult<Naive> {
    // `datetime_new` takes C ints: Cython truncates the int64 year.
    #[allow(clippy::cast_possible_truncation)]
    let year = i64::from(dts.year as i32);
    Naive::new(
        year,
        i64::from(dts.month),
        i64::from(dts.day),
        i64::from(dts.hour),
        i64::from(dts.min),
        i64::from(dts.sec),
        i64::from(dts.us),
    )
    .map_err(|err| {
        PdError::not_implemented(format!(
            "Localizing Timestamps which are outside the range of Python's standard library \
             datetime is not supported ({}).",
            err.message
        ))
        .from_cause(err.into())
    })
}

/// `int(td.total_seconds() * pps)`.
fn delta_units(td: &TimeDelta, reso: Reso) -> i64 {
    #[allow(clippy::cast_precision_loss)]
    let pps = reso.per_second() as f64;
    let product = td.total_seconds() * pps;
    // An offset is within a day, so the product is far inside int64.
    #[allow(clippy::cast_possible_truncation)]
    let value = product.trunc() as i64;
    value
}

/// `_tz_localize_using_tzinfo_api(val, tz, to_utc=True, fold_in)`.
fn api_to_utc(zone: &Zone, val: i64, reso: Reso, fold: u8) -> PdResult<i64> {
    let naive = naive_of(&Dts::from_value(val, reso))?;
    Ok(delta_units(&zone.utcoffset(&naive, fold)?, reso))
}

/// `_tz_localize_using_tzinfo_api(val, tz, to_utc=False)`: the delta and the fold.
fn api_to_local(zone: &Zone, val: i64, reso: Reso) -> PdResult<(i64, u8)> {
    let naive = naive_of(&Dts::from_value(val, reso))?;
    let (local, fold) = zone.fromutc(&naive)?;
    Ok((delta_units(&zone.utcoffset(&local, fold)?, reso), fold))
}

// ---------------------------------------------------------------- errors

/// Whether a shift went past the largest or the smallest value (`BoundaryStatus`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Bound {
    Overflow,
    Underflow,
}

fn bound_of(delta_positive: bool, shift_is_add: bool) -> Bound {
    if delta_positive == shift_is_add {
        Bound::Overflow
    } else {
        Bound::Underflow
    }
}

/// `raise_out_of_bounds(val, err, creso, to_tz)`.
fn out_of_bounds(val: i64, bound: Bound, reso: Reso, to_tz: Option<&Zone>) -> PdError {
    let fmt = Dts::from_value(val, reso).iso_string();
    let target = match to_tz {
        Some(zone) => format!(" to {}", zone.str().unwrap_or_else(|_| zone.repr())),
        None => String::new(),
    };
    match bound {
        Bound::Overflow => PdError::oob_datetime(format!(
            "Converting {fmt}{target} overflows past {}",
            crate::timestamp::naive_str(i64::MAX, reso)
        )),
        Bound::Underflow => PdError::oob_datetime(format!(
            "Converting {fmt}{target} underflows past {}",
            crate::timestamp::naive_str(NAT + 1, reso)
        )),
    }
}

/// `_shift_to_utc(val, delta, creso)`.
fn shift_to_utc(val: i64, delta: i64, reso: Reso) -> PdResult<i64> {
    val.checked_sub(delta)
        .ok_or_else(|| out_of_bounds(val, bound_of(delta > 0, false), reso, None))
}

// ---------------------------------------------------------------- Localizer

#[derive(Clone, Debug)]
enum Mode {
    Utc,
    Fixed(i64),
    /// A zone with a transition table; `last_trans` is set for a zone with a DST rule.
    Table {
        trans: Vec<i64>,
        deltas: Vec<i64>,
        last_trans: Option<i64>,
    },
    /// A zone without key (read from a file): no table, every value asks the zone.
    NoTwin,
}

/// `Localizer(tz, creso)`: converts UTC values of one resolution to wall time.
#[derive(Clone, Debug)]
pub struct Localizer<'a> {
    zone: Option<&'a Zone>,
    reso: Reso,
    mode: Mode,
}

/// `bisect_right_i8(data, val, n)`.
fn bisect_right(data: &[i64], val: i64) -> usize {
    data.partition_point(|&t| t <= val)
}

impl<'a> Localizer<'a> {
    /// The localizer of `zone` (`None`: naive, like UTC) for values in `reso`.
    ///
    /// # Errors
    ///
    /// The `OverflowError` of `get_dst_info` for a fixed offset beyond int64 nanoseconds.
    pub fn new(zone: Option<&'a Zone>, reso: Reso) -> PdResult<Localizer<'a>> {
        let mode = match zone {
            None => Mode::Utc,
            Some(z) if z.is_utc() => Mode::Utc,
            Some(z) if z.zone_data().is_some_and(|(_, keyed)| !keyed) => Mode::NoTwin,
            Some(z) => {
                let info = dst_info(z)?;
                let divisor = 1_000_000_000 / reso.per_second();
                let (trans, deltas) = if divisor == 1 {
                    (info.trans, info.deltas)
                } else {
                    (
                        info.trans
                            .iter()
                            .map(|&t| {
                                if t == NAT + 1 {
                                    t
                                } else {
                                    floor_div(t, divisor)
                                }
                            })
                            .collect(),
                        info.deltas.iter().map(|&d| floor_div(d, divisor)).collect(),
                    )
                };
                if info.zoneinfo {
                    let last_trans = info.has_tz_rule.then(|| {
                        trans.last().copied().unwrap_or(NAT + 1) - 43_200 * reso.per_second()
                    });
                    Mode::Table {
                        trans,
                        deltas,
                        last_trans,
                    }
                } else {
                    Mode::Fixed(deltas.first().copied().unwrap_or(0))
                }
            }
        };
        Ok(Localizer { zone, reso, mode })
    }

    /// `use_utc`.
    pub fn is_utc(&self) -> bool {
        matches!(self.mode, Mode::Utc)
    }

    /// `use_zoneinfo and has_tz_rule and (tdata == NULL or val > last_trans)`.
    fn uses_api(&self, val: i64) -> bool {
        match &self.mode {
            Mode::NoTwin => true,
            Mode::Table {
                last_trans: Some(last),
                ..
            } => val > *last,
            _ => false,
        }
    }

    /// `utc_val_to_local_val(utc_val, &pos, &fold)`: the wall time of a UTC value and its
    /// fold. The value must not be `NaT`.
    ///
    /// # Errors
    ///
    /// `OutOfBoundsDatetime` when the wall time does not fit an `int64`, and the errors
    /// of the zone's `fromutc` for values outside the range of `datetime`.
    pub fn utc_to_local(&self, utc_val: i64) -> PdResult<(i64, u8)> {
        let (delta, fold) = match &self.mode {
            Mode::Utc => return Ok((utc_val, 0)),
            Mode::Fixed(delta) => (*delta, 0),
            _ if self.uses_api(utc_val) => match self.zone {
                Some(zone) => api_to_local(zone, utc_val, self.reso)?,
                None => (0, 0),
            },
            Mode::Table { trans, deltas, .. } => {
                // A value is never below the sentinel `NaT + 1` of `trans[0]`.
                let pos = bisect_right(trans, utc_val).saturating_sub(1);
                let mut fold = 0;
                if pos > 0 {
                    let fold_delta = deltas[pos - 1].wrapping_sub(deltas[pos]);
                    if utc_val.wrapping_sub(fold_delta) < trans[pos] {
                        fold = 1;
                    }
                }
                (deltas[pos], fold)
            }
            Mode::NoTwin => (0, 0),
        };
        let local = utc_val.checked_add(delta).ok_or_else(|| {
            out_of_bounds(utc_val, bound_of(delta > 0, true), self.reso, self.zone)
        })?;
        Ok((local, fold))
    }
}

/// `tz_convert_from_utc_single(utc_val, tz, creso)`.
///
/// # Errors
///
/// See [`Localizer::utc_to_local`].
pub fn tz_convert_from_utc_single(utc_val: i64, zone: Option<&Zone>, reso: Reso) -> PdResult<i64> {
    if utc_val == NAT {
        return Ok(NAT);
    }
    Ok(Localizer::new(zone, reso)?.utc_to_local(utc_val)?.0)
}

/// `tz_convert_from_utc(values, tz, creso)` (`vectorized.pyx`): wall times, `NaT` kept.
///
/// # Errors
///
/// See [`Localizer::utc_to_local`].
pub fn tz_convert_from_utc(values: &[i64], zone: Option<&Zone>, reso: Reso) -> PdResult<Vec<i64>> {
    let info = Localizer::new(zone, reso)?;
    if info.is_utc() {
        return Ok(values.to_vec());
    }
    values
        .iter()
        .map(|&v| {
            if v == NAT {
                Ok(NAT)
            } else {
                Ok(info.utc_to_local(v)?.0)
            }
        })
        .collect()
}

// ---------------------------------------------------------------- tz_localize_to_utc

/// The `ambiguous` argument of `tz_localize_to_utc`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Ambiguous {
    /// `"raise"` (or any other string, and `None`): raise for an ambiguous time.
    Raise,
    /// `"infer"`: infer the DST flag from the order of the values.
    Infer,
    /// `"NaT"`.
    NaT,
    /// A bool per value (a bool is one for every value): `True` takes the DST time.
    Bools(Vec<bool>),
}

/// The `nonexistent` argument of `tz_localize_to_utc`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Nonexistent {
    /// `"raise"` or `None`.
    Raise,
    /// `"NaT"`.
    NaT,
    /// `"shift_forward"`.
    ShiftForward,
    /// `"shift_backward"`.
    ShiftBackward,
    /// A `pandas.Timedelta`: `tz_localize_to_utc` shifts by `delta_to_nanoseconds(td,
    /// reso)` (`datetime.timedelta` is not ported).
    Shift(crate::timedelta::Timedelta),
}

/// `_get_utc_bounds(vals, info)`: the UTC candidates of every wall time with offsets of
/// before (`a`) and after (`b`) a change of the clock, `NaT` where one does not exist.
fn utc_bounds(vals: &[i64], info: &Localizer<'_>) -> PdResult<(Vec<i64>, Vec<i64>)> {
    let reso = info.reso;
    let ppd = reso.per_day();
    let mut result_a = vec![NAT; vals.len()];
    let mut result_b = vec![NAT; vals.len()];
    let (trans, deltas): (&[i64], &[i64]) = match &info.mode {
        Mode::Table { trans, deltas, .. } => (trans, deltas),
        _ => (&[], &[]),
    };
    for (i, &val) in vals.iter().enumerate() {
        if val == NAT {
            continue;
        }
        let (status_left, status_right);
        if info.uses_api(val) {
            let zone = info.zone.ok_or_else(|| PdError::value("no zone"))?;
            let delta0 = api_to_utc(zone, val, reso, 0)?;
            let delta1 = api_to_utc(zone, val, reso, 1)?;
            status_left = match val.checked_sub(delta0).filter(|&v| v != NAT) {
                None => Some(bound_of(delta0 > 0, false)),
                Some(v_left) => {
                    let (local_delta, _) = api_to_local(zone, v_left, reso)?;
                    if v_left.wrapping_add(local_delta) == val {
                        result_a[i] = v_left;
                    }
                    None
                }
            };
            status_right = match val.checked_sub(delta1).filter(|&v| v != NAT) {
                None => Some(bound_of(delta1 > 0, false)),
                Some(v_right) => {
                    let (local_delta, _) = api_to_local(zone, v_right, reso)?;
                    if v_right.wrapping_add(local_delta) == val {
                        result_b[i] = v_right;
                    }
                    None
                }
            };
        } else {
            let n = trans.len();
            let isl = match val.checked_sub(ppd) {
                None => 0,
                Some(search) => bisect_right(trans, search).saturating_sub(1),
            };
            let delta_l = deltas[isl];
            status_left = match val.checked_sub(delta_l).filter(|&v| v != NAT) {
                None => Some(bound_of(delta_l > 0, false)),
                Some(v_left) => {
                    let pos = bisect_right(trans, v_left).saturating_sub(1);
                    if v_left.wrapping_add(deltas[pos]) == val {
                        result_a[i] = v_left;
                    }
                    None
                }
            };
            let isr = match val.checked_add(ppd) {
                None => n - 1,
                Some(search) => bisect_right(trans, search).saturating_sub(1),
            };
            let delta_r = deltas[isr];
            status_right = match val.checked_sub(delta_r).filter(|&v| v != NAT) {
                None => Some(bound_of(delta_r > 0, false)),
                Some(v_right) => {
                    let pos = bisect_right(trans, v_right).saturating_sub(1);
                    if v_right.wrapping_add(deltas[pos]) == val {
                        result_b[i] = v_right;
                    }
                    None
                }
            };
        }
        if result_a[i] == NAT
            && result_b[i] == NAT
            && let (Some(left), Some(_)) = (status_left, status_right)
        {
            return Err(out_of_bounds(val, left, reso, None));
        }
    }
    Ok((result_a, result_b))
}

/// `_get_dst_hours(vals, result_a, result_b)`: the UTC values `ambiguous="infer"` picks.
fn dst_hours(vals: &[i64], result_a: &[i64], result_b: &[i64], reso: Reso) -> PdResult<Vec<i64>> {
    let mut hours = vec![NAT; vals.len()];
    let trans_idx: Vec<usize> = (0..vals.len())
        .filter(|&i| result_a[i] != result_b[i] && result_a[i] != NAT && result_b[i] != NAT)
        .collect();
    if trans_idx.len() == 1 {
        return Err(PdError::value(format!(
            "Cannot infer dst time from {} as there are no repeated times",
            crate::timestamp::naive_str(vals[trans_idx[0]], reso)
        )));
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for &idx in &trans_idx {
        match groups.last_mut() {
            Some(group) if group.last().is_some_and(|&last| idx == last + 1) => group.push(idx),
            _ => groups.push(vec![idx]),
        }
    }
    for group in groups {
        let delta: Vec<i64> = group
            .windows(2)
            .map(|w| result_a[w[1]].wrapping_sub(result_a[w[0]]))
            .collect();
        if group.len() == 1 || delta.iter().all(|&d| d > 0) {
            return Err(PdError::value(format!(
                "{} is an ambiguous time and cannot be inferred.",
                crate::timestamp::naive_str(vals[group[0]], reso)
            )));
        }
        let switches: Vec<usize> = (0..delta.len()).filter(|&k| delta[k] <= 0).collect();
        if switches.len() > 1 {
            return Err(PdError::value(format!(
                "There are {} dst switches when there should only be 1.",
                switches.len()
            )));
        }
        let switch_idx = switches[0] + 1;
        for (k, &idx) in group.iter().enumerate() {
            hours[idx] = if k < switch_idx {
                result_a[idx]
            } else {
                result_b[idx]
            };
        }
    }
    Ok(hours)
}

/// `tz_localize_to_utc(vals, tz, ambiguous, nonexistent, creso)`: UTC values of wall times.
///
/// # Errors
///
/// `ValueError` for an ambiguous or a nonexistent time the options do not resolve, for a
/// bool array of another length and for a shift that lands on a nonexistent time;
/// `OutOfBoundsDatetime` past the range of `int64`; `NotImplementedError` where a value
/// outside the range of `datetime` must be asked of the zone; first the `ValueError` of
/// a `datetime.timezone` or `TzInfo` of a day or more ([`checked_zone`]).
pub fn tz_localize_to_utc(
    vals: &[i64],
    zone: Option<&Zone>,
    ambiguous: &Ambiguous,
    nonexistent: &Nonexistent,
    reso: Reso,
) -> PdResult<Vec<i64>> {
    // A zone Python cannot make is refused before anything else.
    zone.map(check_zone).transpose()?;
    let Some(zone_ref) = zone.filter(|z| !z.is_utc()) else {
        return Ok(vals.to_vec());
    };
    if vals.is_empty() {
        return Ok(Vec::new());
    }
    let info = Localizer::new(Some(zone_ref), reso)?;
    let pph = reso.per_day() / 24;
    if let Ambiguous::Bools(flags) = ambiguous
        && flags.len() != vals.len()
    {
        return Err(PdError::value(
            "Length of ambiguous bool-array must be the same size as vals",
        ));
    }
    let (shift_forward, shift_backward, shift_delta, fill_nonexist) = match nonexistent {
        Nonexistent::ShiftForward => (true, false, 0, false),
        Nonexistent::ShiftBackward => (false, true, 0, false),
        Nonexistent::Shift(delta) => (false, false, delta.to_reso_value(reso)?, false),
        Nonexistent::NaT => (false, false, 0, true),
        Nonexistent::Raise => (false, false, 0, false),
    };
    if let Mode::Fixed(delta) = info.mode {
        return vals
            .iter()
            .map(|&v| {
                if v == NAT {
                    return Ok(NAT);
                }
                let r = shift_to_utc(v, delta, reso)?;
                if r == NAT {
                    return Err(out_of_bounds(v, Bound::Underflow, reso, None));
                }
                Ok(r)
            })
            .collect();
    }
    let (result_a, result_b) = utc_bounds(vals, &info)?;
    let hours = if *ambiguous == Ambiguous::Infer {
        dst_hours(vals, &result_a, &result_b, reso)?
    } else {
        Vec::new()
    };
    let (trans, deltas): (&[i64], &[i64]) = match &info.mode {
        Mode::Table { trans, deltas, .. } => (trans, deltas),
        _ => (&[], &[]),
    };
    let mut delta_idx_offset = 0;
    if let Some(&first_delta) = deltas.first()
        && (((shift_forward || shift_delta > 0) && first_delta > 0)
            || ((shift_backward || shift_delta < 0) && first_delta < 0))
    {
        delta_idx_offset = 1;
    }
    let mut result = vec![NAT; vals.len()];
    for (i, &val) in vals.iter().enumerate() {
        let (left, right) = (result_a[i], result_b[i]);
        if val == NAT {
            continue;
        }
        if left != NAT && right != NAT {
            if left == right {
                result[i] = left;
            } else if *ambiguous == Ambiguous::Infer && hours[i] != NAT {
                result[i] = hours[i];
            } else if let Ambiguous::Bools(flags) = ambiguous {
                result[i] = if flags[i] { left } else { right };
            } else if *ambiguous == Ambiguous::NaT {
                result[i] = NAT;
            } else {
                return Err(PdError::value(format!(
                    "Cannot infer dst time from {}, try using the 'ambiguous' argument",
                    crate::timestamp::naive_str(val, reso)
                )));
            }
        } else if left != NAT {
            result[i] = left;
        } else if right != NAT {
            result[i] = right;
        } else if shift_forward || shift_backward || shift_delta != 0 {
            let remaining = modulo(val, pph);
            let new_local = if shift_delta != 0 {
                if -remaining <= shift_delta && shift_delta < pph - remaining {
                    let text = match nonexistent {
                        Nonexistent::Shift(delta) => delta.str(),
                        _ => String::new(),
                    };
                    return Err(PdError::value(format!(
                        "The provided timedelta will relocalize on a nonexistent time: {text}"
                    )));
                }
                val.checked_add(shift_delta).ok_or_else(|| {
                    out_of_bounds(val, bound_of(shift_delta > 0, true), reso, None)
                })?
            } else if shift_forward {
                val.wrapping_add(pph - remaining)
            } else {
                val.wrapping_sub(remaining).wrapping_sub(1)
            };
            let delta;
            if info.uses_api(new_local) {
                let fold = u8::from(!(shift_forward || shift_delta > 0));
                delta = api_to_utc(zone_ref, new_local, reso, fold)?;
                result[i] = shift_to_utc(new_local, delta, reso)?;
            } else {
                let n = trans.len();
                let mut delta_idx = bisect_right(trans, new_local);
                if delta_idx == n {
                    delta_idx = n - 1;
                    while delta_idx > 0
                        && shift_to_utc(new_local, deltas[delta_idx], reso)? < trans[delta_idx]
                    {
                        delta_idx -= 1;
                    }
                } else if (shift_forward || shift_delta > 0)
                    && deltas[delta_idx.saturating_sub(1)] >= 0
                {
                    delta_idx = delta_idx.saturating_sub(1);
                } else {
                    delta_idx = delta_idx.saturating_sub(delta_idx_offset);
                }
                delta = deltas[delta_idx];
                result[i] = shift_to_utc(new_local, delta, reso)?;
            }
            if result[i] == NAT {
                return Err(out_of_bounds(
                    new_local,
                    bound_of(delta > 0, false),
                    reso,
                    None,
                ));
            }
        } else if fill_nonexist {
            result[i] = NAT;
        } else {
            return Err(PdError::value(format!(
                "{} is a nonexistent time due to daylight savings time. Try using the \
                 'nonexistent' argument.",
                crate::timestamp::naive_str(val, reso)
            )));
        }
    }
    Ok(result)
}

/// `tz_localize_to_utc_single(val, tz, ambiguous, nonexistent, creso)`.
///
/// # Errors
///
/// See [`tz_localize_to_utc`].
pub fn tz_localize_to_utc_single(
    val: i64,
    zone: Option<&Zone>,
    ambiguous: &Ambiguous,
    nonexistent: &Nonexistent,
    reso: Reso,
) -> PdResult<i64> {
    let Some(z) = zone else {
        return Ok(val);
    };
    // A zone Python cannot make is refused before anything else.
    check_zone(z)?;
    if val == NAT || z.is_utc() {
        return Ok(val);
    }
    if let Zone::Py(Tz::Std(s)) = z {
        // `int(tz.utcoffset(None).total_seconds()) * periods_per_second(creso)` into an
        // int64: a valid `datetime.timezone` (below a day) always fits.
        let delta = trunc_seconds(&s.offset)
            .checked_mul(reso.per_second())
            .ok_or_else(|| {
                PdError::new("OverflowError", "Python int too large to convert to C long")
            })?;
        return shift_to_utc(val, delta, reso);
    }
    let fixed = match z.zone_data() {
        None => true,
        Some((data, keyed)) => keyed && data.fixed_offset,
    };
    if fixed {
        let info = dst_info(z)?;
        let divisor = 1_000_000_000 / reso.per_second();
        let delta = floor_div(info.deltas.first().copied().unwrap_or(0), divisor);
        return shift_to_utc(val, delta, reso);
    }
    Ok(tz_localize_to_utc(&[val], zone, ambiguous, nonexistent, reso)?[0])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn min_trans_seconds_is_the_ceiling_of_the_sentinel() {
        assert_eq!(MIN_TRANS_SECONDS, -9_223_372_036);
    }

    #[test]
    fn int_of_strings() {
        assert_eq!(py_int(" +05").ok(), Some(5));
        assert_eq!(py_int("-3_0").ok(), Some(-30));
        assert!(py_int("+").is_err());
        assert!(py_int("1__0").is_err());
    }
}
