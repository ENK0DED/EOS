//! `pandas.Timestamp` (`timestamps.pyx`, `conversion.pyx`).
//!
//! A timestamp is an `int64` count of its unit since 1970-01-01 UTC (`_value`, `_creso`),
//! a zone, the wall-clock fields in that zone (`npy_datetimestruct`) and the fold. The
//! `datetime` it subclasses holds the same fields, but with the year 1970 or 1972 (by leap
//! year) outside 1..9999 ([`Timestamp::pass_year`]). Code that reads the `datetime`
//! fields sees that year: the `utcoffset` of a zone of a fixed offset, and `normalize`
//! (`pydatetime_to_dtstruct`). A `ZoneInfo` (and pendulum's `Timezone`) first calls
//! `toordinal`, which builds `datetime(self._year, ...)` and raises `NotImplementedError`
//! (from its `ValueError`) outside 1..9999, so `utcoffset`, `dst`, `tzname`, `str` and
//! `isoformat` raise there; for a year beyond a C `int` (the seconds near `-2**63`)
//! `datetime(...)` raises `OverflowError("signed integer is less than minimum")`, which
//! passes unchanged.
//! `NaT` is `None` in the results of this module.

use eos_time::pyint::{floor_div, modulo};
use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

use eos_time::datetime::{Date, DateClass, DateTime, DtClass, Naive};
use eos_time::timedelta::TimeDelta;
use eos_time::tz::{self, Tz};

use crate::dts::{Dts, days_to_ymd, is_leapyear, ymd_to_days};
use crate::error::{PdError, PdResult};
use crate::timedelta::Timedelta;
use crate::unit::{NAT, NpyUnit, Reso, floor_divmod};
use crate::zone::{
    Ambiguous, Localizer, Nonexistent, TimezoneKey, TzArg, Zone, maybe_get_tz,
    tz_convert_from_utc_single, tz_localize_to_utc_single,
};

/// `pandas.Timestamp`.
///
/// `==` and [`Hash`] go by the instant and whether the timestamp is aware: values in
/// different units or zones are equal where pandas finds them equal, and a naive value is
/// never equal to an aware one. The ordering is `None` between a naive and an aware value
/// (pandas raises `TypeError`). Python's `hash()` breaks this for values outside the
/// years 1 to 9999 (it hashes `_value`, which depends on the unit): that is modelled by
/// [`Timestamp::hash_key`], not by [`Hash`].
#[derive(Clone, Debug)]
pub struct Timestamp {
    value: i64,
    reso: Reso,
    tz: Option<Zone>,
    fold: u8,
    dts: Dts,
}

/// `_TSObject`: the intermediate result of the conversions to a timestamp.
#[derive(Clone, Debug)]
pub(crate) struct TsObject {
    pub(crate) dts: Dts,
    pub(crate) value: i64,
    pub(crate) tz: Option<Zone>,
    pub(crate) fold: u8,
    pub(crate) reso: Reso,
}

impl TsObject {
    pub(crate) fn nat(tz: Option<Zone>) -> TsObject {
        TsObject {
            dts: Dts::default(),
            value: NAT,
            tz,
            fold: 0,
            reso: Reso::Ns,
        }
    }
}

/// A `datetime.datetime` (or a subclass such as pendulum's `DateTime`) given to pandas.
#[derive(Clone, Debug)]
pub struct PyDateTime {
    /// The `eos-time` value: fields, fold, zone and class.
    pub dt: DateTime,
}

/// What a timestamp is built from (`ts_input`).
#[derive(Clone, Debug)]
pub enum TsInput {
    /// A string, parsed by `convert_str_to_tsobject`.
    Str(String),
    /// An int: a count of `unit` (default ns).
    Int(i64),
    /// A float: a count of `unit`.
    Float(f64),
    /// A `datetime.datetime` or subclass.
    DateTime(PyDateTime),
    /// A `datetime.date`.
    Date(Date),
    /// A `Timestamp`.
    Timestamp(Timestamp),
    /// `None`, `NaT` or `NaN`.
    Null,
}

/// `str(Timestamp._from_value_and_reso(value, reso, None))`: the text of a naive value.
pub fn naive_str(value: i64, reso: Reso) -> String {
    if value == NAT {
        return "NaT".to_owned();
    }
    let dts = Dts::from_value(value, reso);
    iso_naive(&dts, ' ', Timespec::Auto)
}

/// The `timespec` argument of `isoformat`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timespec {
    /// `auto`.
    Auto,
    /// `hours`.
    Hours,
    /// `minutes`.
    Minutes,
    /// `seconds`.
    Seconds,
    /// `milliseconds`.
    Milliseconds,
    /// `microseconds`.
    Microseconds,
    /// `nanoseconds` (pandas only).
    Nanoseconds,
}

impl Timespec {
    /// The timespec of its name.
    ///
    /// # Errors
    ///
    /// `ValueError("Unknown timespec value")`, as `datetime.isoformat` raises it.
    pub fn parse(name: &str) -> PdResult<Timespec> {
        Ok(match name {
            "auto" => Timespec::Auto,
            "hours" => Timespec::Hours,
            "minutes" => Timespec::Minutes,
            "seconds" => Timespec::Seconds,
            "milliseconds" => Timespec::Milliseconds,
            "microseconds" => Timespec::Microseconds,
            "nanoseconds" => Timespec::Nanoseconds,
            _ => return Err(PdError::value("Unknown timespec value")),
        })
    }
}

/// `datetime.isoformat` of the fields of `dts` (any year, unpadded beyond four digits),
/// without the offset and the nanoseconds.
fn iso_naive(dts: &Dts, sep: char, timespec: Timespec) -> String {
    let date = format!("{:04}-{:02}-{:02}", dts.year, dts.month, dts.day);
    let (h, m, s, us) = (dts.hour, dts.min, dts.sec, dts.us);
    let time = match timespec {
        Timespec::Hours => format!("{h:02}"),
        Timespec::Minutes => format!("{h:02}:{m:02}"),
        Timespec::Seconds => format!("{h:02}:{m:02}:{s:02}"),
        Timespec::Milliseconds => format!("{h:02}:{m:02}:{s:02}.{:03}", us / 1000),
        Timespec::Microseconds | Timespec::Nanoseconds => {
            format!("{h:02}:{m:02}:{s:02}.{us:06}")
        }
        Timespec::Auto if us != 0 => format!("{h:02}:{m:02}:{s:02}.{us:06}"),
        Timespec::Auto => format!("{h:02}:{m:02}:{s:02}"),
    };
    let mut out = format!("{date}{sep}{time}");
    let nanos = dts.ps / 1000;
    if (nanos != 0 || timespec == Timespec::Nanoseconds)
        && (timespec == Timespec::Nanoseconds || (timespec == Timespec::Auto && nanos != 0))
    {
        if us != 0 || timespec == Timespec::Nanoseconds {
            out.push_str(&format!("{nanos:03}"));
        } else {
            out.push_str(&format!(".{nanos:09}"));
        }
    }
    out
}

/// `check_overflows(obj, reso)`.
pub(crate) fn check_overflows(obj: &TsObject) -> PdResult<()> {
    let reso = obj.reso;
    let lower = Dts::from_value(NAT + 1, reso);
    let upper = Dts::from_value(i64::MAX, reso);
    if obj.dts.year == lower.year {
        if obj.value >= 0 {
            return Err(PdError::oob_datetime(format!(
                "Converting {} underflows past {}",
                obj.dts.iso_string(),
                naive_str(NAT + 1, reso)
            )));
        }
    } else if obj.dts.year == upper.year && obj.value <= 0 {
        return Err(PdError::oob_datetime(format!(
            "Converting {} overflows past {}",
            obj.dts.iso_string(),
            naive_str(i64::MAX, reso)
        )));
    }
    Ok(())
}

/// `check_nat_sentinel(value, dts, reso)`.
pub(crate) fn check_nat_sentinel(value: i64, dts: &Dts, reso: Reso) -> PdResult<()> {
    if value == NAT {
        return Err(PdError::oob_datetime(format!(
            "Out of bounds {} timestamp: {}",
            reso.attrname(),
            dts.iso_string_ns()
        )));
    }
    Ok(())
}

/// `maybe_localize_tso(obj, tz, reso)`: the wall fields and fold of the UTC value in the
/// zone, then the bounds checks.
pub(crate) fn maybe_localize_tso(
    obj: &mut TsObject,
    tz: Option<&Zone>,
    reso: Reso,
) -> PdResult<()> {
    if let Some(zone) = tz {
        let info = Localizer::new(Some(zone), reso)?;
        if !info.is_utc() && obj.value != NAT {
            let (local, fold) = info.utc_to_local(obj.value)?;
            obj.fold = fold;
            obj.dts = Dts::from_value(local, reso);
        }
        obj.tz = Some(zone.clone());
    }
    if obj.value != NAT {
        obj.dts.check_bounds(reso)?;
        check_overflows(obj)?;
    }
    Ok(())
}

/// The fields a `datetime` (or `Timestamp`) has, as `pydatetime_to_dtstruct` reads them.
#[derive(Clone, Debug)]
pub(crate) struct DtFields {
    pub(crate) dts: Dts,
    pub(crate) fold: u8,
    pub(crate) tz: Option<Zone>,
    /// A `Timestamp`: its nanoseconds go into the struct.
    pub(crate) nanosecond: Option<i32>,
    /// The `datetime` fields (with the year 1970/1972 for a timestamp outside 1..9999).
    pub(crate) naive: Naive,
}

impl DtFields {
    pub(crate) fn of_datetime(dt: &DateTime) -> DtFields {
        let n = dt.n;
        DtFields {
            dts: Dts::new(
                n.year,
                n.month.cast_signed(),
                n.day.cast_signed(),
                n.hour.cast_signed(),
                n.minute.cast_signed(),
                n.second.cast_signed(),
                n.microsecond.cast_signed(),
            ),
            fold: dt.fold,
            tz: dt.tz.clone().map(Zone::Py),
            nanosecond: None,
            naive: n,
        }
    }

    /// The fields of `datetime(..., tzinfo=tz, fold=fold)`.
    pub(crate) fn of_naive(naive: Naive, fold: u8, tz: Option<Zone>) -> DtFields {
        let mut fields = DtFields::of_datetime(&DateTime::new(naive, fold, None, DtClass::Stdlib));
        fields.tz = tz;
        fields
    }

    pub(crate) fn of_timestamp(ts: &Timestamp) -> DtFields {
        let mut dts = ts.dts;
        dts.ps = 0;
        dts.atto = 0;
        DtFields {
            dts,
            fold: ts.fold,
            tz: ts.tz.clone(),
            nanosecond: Some(ts.nanosecond()),
            naive: ts.pass_naive(),
        }
    }
}

/// `int(offset.total_seconds() * pps)`.
fn offset_units(offset: &TimeDelta, reso: Reso) -> i64 {
    #[allow(clippy::cast_precision_loss)]
    let product = offset.total_seconds() * reso.per_second() as f64;
    #[allow(clippy::cast_possible_truncation)]
    let value = product.trunc() as i64;
    value
}

/// `datetime.astimezone(tz)` of aware fields.
pub(crate) fn astimezone(fields: &DtFields, target: &Zone) -> PdResult<DtFields> {
    let source = fields.tz.as_ref().ok_or_else(|| PdError::value("naive"))?;
    if let (Zone::Py(a), Zone::Py(b)) = (source, target)
        && a.is(b)
    {
        return Ok(fields.clone());
    }
    let offset = source.utcoffset(&fields.naive, fields.fold)?;
    let utc = fields.naive.add(&offset.neg()?)?;
    let (local, fold) = target.fromutc(&utc)?;
    let mut out = fields.clone();
    out.naive = local;
    out.fold = fold;
    out.tz = Some(target.clone());
    out.dts = Dts::new(
        local.year,
        local.month.cast_signed(),
        local.day.cast_signed(),
        local.hour.cast_signed(),
        local.minute.cast_signed(),
        local.second.cast_signed(),
        local.microsecond.cast_signed(),
    );
    Ok(out)
}

/// `convert_datetime_to_tsobject(ts, tz, nanos, reso)`.
pub(crate) fn convert_datetime_to_tsobject(
    input: &DtFields,
    tz: Option<&Zone>,
    nanos: i32,
    reso: Reso,
) -> PdResult<TsObject> {
    let mut ts = input.clone();
    let fold = input.fold;
    let obj_tz;
    match tz {
        Some(zone) => {
            if ts.tz.is_some() {
                ts = astimezone(&ts, zone)?;
                obj_tz = ts.tz.clone();
            } else {
                ts.tz = Some(zone.clone());
                obj_tz = Some(zone.clone());
            }
        }
        None => obj_tz = ts.tz.clone(),
    }
    let mut dts = ts.dts;
    if let Some(ns) = input.nanosecond {
        dts.ps = ns * 1000;
    }
    if nanos != 0 {
        dts.ps = nanos * 1000;
    }
    let mut value = dts.to_value(reso).map_err(|err| {
        PdError::oob_datetime(format!("Out of bounds {} timestamp", reso.attrname()))
            .from_cause(err)
    })?;
    if let Some(zone) = obj_tz.as_ref().filter(|z| !z.is_utc()) {
        let offset = zone.utcoffset(&ts.naive, ts.fold)?;
        let offset_val = offset_units(&offset, reso);
        value = value.checked_sub(offset_val).ok_or_else(|| {
            PdError::oob_datetime(format!(
                "Out of bounds {} timestamp: {}",
                reso.attrname(),
                dts.iso_string_ns()
            ))
        })?;
    }
    check_nat_sentinel(value, &dts, reso)?;
    let obj = TsObject {
        dts,
        value,
        tz: obj_tz,
        fold,
        reso,
    };
    check_overflows(&obj)?;
    Ok(obj)
}

/// The text of a float in pandas' messages: `str(float)`.
fn float_str(x: f64) -> String {
    eos_numeric::pyfmt::float_repr(x)
}

/// `precision_from_unit(in_reso, out_reso)`: the factor and its digit count less one.
pub(crate) fn precision_from_unit(in_unit: NpyUnit, out: NpyUnit) -> PdResult<(i64, i32)> {
    let in_unit = if in_unit == NpyUnit::Generic {
        NpyUnit::Nano
    } else {
        in_unit
    };
    let per_second = || match out.supported() {
        r if out == r.npy() => Ok(r.per_second()),
        _ => conversion_factor(NpyUnit::Second, out),
    };
    let m = match in_unit {
        NpyUnit::Year => per_second()? * 31_556_952,
        NpyUnit::Month => per_second()? * 2_629_746,
        u => conversion_factor(u, out)?,
    };
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    let p = (m as f64).log10() as i32;
    Ok((m, p))
}

/// `get_conversion_factor(from_unit, to_unit)`.
///
/// # Errors
///
/// `ValueError` for the generic unit, for `from` finer than `to` and for a conversion
/// from months or years, `OverflowError("result would overflow")` past `int64`.
pub(crate) fn conversion_factor(from: NpyUnit, to: NpyUnit) -> PdResult<i64> {
    if from == NpyUnit::Generic || to == NpyUnit::Generic {
        return Err(PdError::value("unit-less resolutions are not supported"));
    }
    if from > to {
        return Err(PdError::value("from_unit must be <= to_unit"));
    }
    if from == to {
        return Ok(1);
    }
    if from <= NpyUnit::Month {
        return Err(PdError::value(
            "Converting from M or Y units is not supported.",
        ));
    }
    let steps: [(NpyUnit, i64); 12] = [
        (NpyUnit::Week, 7),
        (NpyUnit::Day, 24),
        (NpyUnit::Hour, 60),
        (NpyUnit::Minute, 60),
        (NpyUnit::Second, 1000),
        (NpyUnit::Milli, 1000),
        (NpyUnit::Micro, 1000),
        (NpyUnit::Nano, 1000),
        (NpyUnit::Pico, 1000),
        (NpyUnit::Femto, 1000),
        (NpyUnit::Atto, 1),
        (NpyUnit::Generic, 1),
    ];
    let mut factor: i64 = 1;
    for (unit, step) in steps {
        if unit >= from && unit < to {
            factor = factor
                .checked_mul(step)
                .ok_or_else(|| PdError::overflow("result would overflow"))?;
        }
    }
    Ok(factor)
}

/// A number given with `unit=`.
#[derive(Clone, Copy, Debug)]
pub enum Number {
    /// A Python `int` within `int64`.
    Int(i64),
    /// A Python `float`.
    Float(f64),
}

impl Number {
    fn text(self) -> String {
        match self {
            Number::Int(i) => i.to_string(),
            Number::Float(f) => float_str(f),
        }
    }
}

/// `str(np.datetime64(value, unit))` for the year and month units.
fn datetime64_str(value: i64, unit: NpyUnit) -> String {
    let (year, month) = match unit {
        NpyUnit::Year => (1970_i64.wrapping_add(value), None),
        _ => {
            let (q, r) = floor_divmod(value, 12);
            (1970_i64.wrapping_add(q), Some(r + 1))
        }
    };
    let year_text = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else {
        year.to_string()
    };
    match month {
        Some(m) => format!("{year_text}-{m:02}"),
        None => year_text,
    }
}

/// `cast_from_unit(ts, unit, out_reso)`.
pub(crate) fn cast_from_unit(ts: Number, unit: Option<&str>, out: Reso) -> PdResult<i64> {
    let unit_text = unit.unwrap_or("None");
    let oob = || {
        PdError::oob_datetime(format!(
            "cannot convert input {} with the unit '{unit_text}'",
            ts.text()
        ))
    };
    if let Some(u @ ("Y" | "M")) = unit {
        let npy = if u == "Y" {
            NpyUnit::Year
        } else {
            NpyUnit::Month
        };
        let ival = match ts {
            Number::Int(i) => i,
            Number::Float(f) => {
                if f.is_infinite() {
                    return Err(oob());
                }
                if f.fract() != 0.0 || f.is_nan() {
                    return Err(PdError::value(format!(
                        "Conversion of non-round float with unit={u} is ambiguous"
                    )));
                }
                // `np.datetime64(int(ts), unit)` of an int beyond int64.
                eos_numeric::py::int(f)
                    .ok_or_else(|| oob().from_cause(PdError::overflow("int too big to convert")))?
            }
        };
        if ival == NAT {
            return Ok(NAT);
        }
        let mut dts = Dts::new(1970, 1, 1, 0, 0, 0, 0);
        match npy {
            NpyUnit::Year => dts.year = 1970_i64.wrapping_add(ival),
            _ => {
                let (q, r) = floor_divmod(ival, 12);
                dts.year = 1970_i64.wrapping_add(q);
                dts.month = i32::try_from(r).unwrap_or(0) + 1;
            }
        }
        return dts.to_value(out).map_err(|err| {
            PdError::oob_datetime(format!(
                "Out of bounds {} timestamp: {}",
                out.attrname(),
                datetime64_str(ival, npy)
            ))
            .from_cause(err)
        });
    }
    let in_unit = NpyUnit::from_abbrev(unit)?;
    let base: i128 = match ts {
        Number::Int(i) => i128::from(i),
        Number::Float(f) => {
            if f.is_infinite() {
                return Err(oob().from_cause(PdError::overflow(
                    "cannot convert float infinity to integer",
                )));
            }
            if f.is_nan() {
                return Err(PdError::value("cannot convert float NaN to integer"));
            }
            match eos_numeric::py::int(f) {
                Some(v) => i128::from(v),
                None => {
                    return Err(oob().from_cause(PdError::overflow(
                        "Python int too large to convert to C long",
                    )));
                }
            }
        }
    };
    let too_large = || {
        oob().from_cause(PdError::overflow(
            "Python int too large to convert to C long",
        ))
    };
    if out.npy() < in_unit && in_unit != NpyUnit::Generic {
        let (m, _) = precision_from_unit(out.npy(), in_unit)?;
        return i64::try_from(base.div_euclid(i128::from(m))).map_err(|_| too_large());
    }
    let (m, p) = precision_from_unit(in_unit, out.npy())?;
    let frac_part = match ts {
        Number::Int(_) => 0,
        Number::Float(f) => {
            #[allow(clippy::cast_precision_loss)]
            let frac = f - base as f64;
            let frac = if p != 0 {
                eos_numeric::py::round_digits(frac, usize::try_from(p).unwrap_or(0))
            } else {
                frac
            };
            #[allow(clippy::cast_precision_loss)]
            let scaled = frac * m as f64;
            match eos_numeric::py::int(scaled) {
                Some(v) => i128::from(v),
                None => return Err(too_large()),
            }
        }
    };
    i64::try_from(base * i128::from(m) + frac_part).map_err(|_| too_large())
}

/// The resolution of a number given with `unit=`.
fn default_reso_of(unit: Option<&str>) -> PdResult<Reso> {
    Ok(NpyUnit::from_abbrev(Some(unit.unwrap_or("ns")))?.default_reso())
}

/// `convert_to_tsobject(ts, tz, unit, dayfirst=0, yearfirst=0, nanos)`.
pub(crate) fn convert_to_tsobject(
    input: &TsInput,
    tz: Option<&Zone>,
    unit: Option<&str>,
    nanos: i32,
) -> PdResult<TsObject> {
    convert_to_tsobject_out(input, tz, unit, nanos, None)
}

/// `convert_to_tsobject(ts, tz, unit, dayfirst=0, yearfirst=0, nanos, out_unit=out_unit)`:
/// an int (or a float without fraction) goes into `out_reso`, or into the default unit of
/// `unit` (`get_default_reso`) where `out_reso` is `None`.
pub(crate) fn convert_to_tsobject_out(
    input: &TsInput,
    tz: Option<&Zone>,
    unit: Option<&str>,
    nanos: i32,
    out_reso: Option<Reso>,
) -> PdResult<TsObject> {
    let mut obj = TsObject::nat(None);
    match input {
        TsInput::Str(s) => return crate::parse::convert_str_to_tsobject(s, tz, None),
        TsInput::Null => {}
        TsInput::Int(_) | TsInput::Float(_)
            if matches!(input, TsInput::Int(_))
                || matches!(input, TsInput::Float(f) if f.fract() == 0.0) =>
        {
            let value = match input {
                TsInput::Int(i) => *i,
                TsInput::Float(f) => eos_numeric::py::int(*f).ok_or_else(|| {
                    PdError::oob_datetime(format!("Out of bounds timestamp {}", float_str(*f)))
                })?,
                _ => NAT,
            };
            if value != NAT {
                let reso = match out_reso {
                    Some(out) => out,
                    None => default_reso_of(unit)?,
                };
                let unit = Some(unit.unwrap_or("ns"));
                let number = Number::Int(value);
                let v = cast_from_unit(number, unit, reso)?;
                obj.value = v;
                obj.reso = reso;
                obj.dts = Dts::from_value(v, reso);
            }
        }
        TsInput::Float(f) => {
            let f = *f;
            #[allow(clippy::cast_precision_loss)]
            let nat = NAT as f64;
            if !f.is_nan() && f != nat {
                let v = cast_from_unit(Number::Float(f), unit, Reso::Ns)?;
                obj.value = v;
                obj.dts = Dts::from_value(v, Reso::Ns);
            }
        }
        TsInput::Int(_) => {}
        TsInput::DateTime(dt) => {
            let reso = if nanos == 0 { Reso::Us } else { Reso::Ns };
            return convert_datetime_to_tsobject(&DtFields::of_datetime(&dt.dt), tz, nanos, reso);
        }
        TsInput::Timestamp(ts) => {
            let reso = if nanos == 0 { ts.reso } else { Reso::Ns };
            return convert_datetime_to_tsobject(&DtFields::of_timestamp(ts), tz, nanos, reso);
        }
        TsInput::Date(d) => {
            let naive = Naive::new(d.year, i64::from(d.month), i64::from(d.day), 0, 0, 0, 0)?;
            let fields = DtFields::of_datetime(&DateTime::new(naive, 0, None, DtClass::Stdlib));
            return convert_datetime_to_tsobject(&fields, tz, 0, Reso::S);
        }
    }
    let reso = obj.reso;
    maybe_localize_tso(&mut obj, tz, reso)?;
    Ok(obj)
}

/// `ambiguous` as a Python caller passes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AmbiguousArg {
    /// `True` or `False`.
    Bool(bool),
    /// A string: `"raise"` and `"NaT"` are valid.
    Str(String),
    /// A list: rejected with the `ValueError` of a bad string, because Cython compiles
    /// `ambiguous not in {"NaT", "raise"}` into `==` comparisons, not a set lookup.
    List(Vec<bool>),
}

/// `nonexistent` as a Python caller passes it (a `datetime.timedelta` is not ported).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NonexistentArg {
    /// A string: `"raise"`, `"NaT"`, `"shift_forward"` and `"shift_backward"` are valid.
    Str(String),
    /// A `pandas.Timedelta`: a shift of the nonexistent wall times.
    Timedelta(Timedelta),
    /// Another Python object (a list, a number), by its `repr`: pandas refuses it where it
    /// refuses an unknown string, since it equals no valid string.
    Other(String),
}

impl Default for AmbiguousArg {
    fn default() -> Self {
        AmbiguousArg::Str("raise".to_owned())
    }
}

impl Default for NonexistentArg {
    fn default() -> Self {
        NonexistentArg::Str("raise".to_owned())
    }
}

/// The checks of `Timestamp.tz_localize` on `ambiguous` and `nonexistent`.
fn localize_args(
    ambiguous: &AmbiguousArg,
    nonexistent: &NonexistentArg,
) -> PdResult<(Ambiguous, Nonexistent)> {
    let ambiguous = match ambiguous {
        AmbiguousArg::Bool(b) => Ambiguous::Bools(vec![*b]),
        AmbiguousArg::Str(s) if s == "raise" => Ambiguous::Raise,
        AmbiguousArg::Str(s) if s == "NaT" => Ambiguous::NaT,
        AmbiguousArg::Str(_) | AmbiguousArg::List(_) => {
            return Err(PdError::value(
                "'ambiguous' parameter must be one of: True, False, 'NaT', 'raise' (default)",
            ));
        }
    };
    let text = match nonexistent {
        NonexistentArg::Timedelta(td) => return Ok((ambiguous, Nonexistent::Shift(td.clone()))),
        NonexistentArg::Str(text) => text.as_str(),
        NonexistentArg::Other(_) => "",
    };
    let nonexistent = match text {
        "raise" => Nonexistent::Raise,
        "NaT" => Nonexistent::NaT,
        "shift_forward" => Nonexistent::ShiftForward,
        "shift_backward" => Nonexistent::ShiftBackward,
        _ => {
            return Err(PdError::value(
                "The nonexistent argument must be one of 'raise', 'NaT', 'shift_forward', \
                 'shift_backward' or a timedelta object",
            ));
        }
    };
    Ok((ambiguous, nonexistent))
}

/// The arguments of `Timestamp(...)` besides the input.
#[derive(Clone, Debug, Default)]
pub struct NewArgs {
    /// `tz`: `None` when not passed, `Some(TzArg::None)` for an explicit `tz=None`.
    pub tz: Option<TzArg>,
    /// `unit`.
    pub unit: Option<String>,
    /// `nanosecond`.
    pub nanosecond: Option<i64>,
    /// `fold`.
    pub fold: Option<i64>,
}

/// The comparison operators.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CmpOp {
    /// `<`.
    Lt,
    /// `<=`.
    Le,
    /// `==`.
    Eq,
    /// `!=`.
    Ne,
    /// `>`.
    Gt,
    /// `>=`.
    Ge,
}

impl CmpOp {
    /// Whether an ordering satisfies the operator.
    pub fn holds(self, ordering: Ordering) -> bool {
        match self {
            CmpOp::Lt => ordering == Ordering::Less,
            CmpOp::Le => ordering != Ordering::Greater,
            CmpOp::Eq => ordering == Ordering::Equal,
            CmpOp::Ne => ordering != Ordering::Equal,
            CmpOp::Gt => ordering == Ordering::Greater,
            CmpOp::Ge => ordering != Ordering::Less,
        }
    }
}

/// What `hash()` of a timestamp is computed from: two timestamps have the same hash if and
/// only if their keys are equal.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum HashKey {
    /// `hash(self._value)`, the hash of the int.
    Int(i64),
    /// `datetime.__hash__` of a naive value: its fields.
    Naive(Naive),
    /// `datetime.__hash__` of an aware value: microseconds since 0001-01-01 UTC.
    Aware(i128),
}

/// `hash(int)` of CPython for an `int64`.
pub fn int_hash(value: i64) -> i64 {
    const MODULUS: i128 = (1 << 61) - 1;
    let v = i128::from(value);
    let h = v.abs() % MODULUS;
    let h = if v < 0 { -h } else { h };
    // Within the 61-bit modulus, so it fits.
    let h = i64::try_from(h).unwrap_or(0);
    if h == -1 { -2 } else { h }
}

/// The rounding modes of `round_nsint64`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoundTo {
    /// `floor`.
    MinusInfty,
    /// `ceil`.
    PlusInfty,
    /// `round`: halves to even.
    NearestHalfEven,
}

/// The `OverflowError` of Cython's `overflowcheck`.
pub(crate) fn value_too_large() -> PdError {
    PdError::overflow("value too large")
}

/// `value % unit` of Python for `unit != 0` (`i64::MIN % -1` is 0, not an overflow).
fn rem_floor(value: i64, unit: i64) -> i64 {
    if unit == -1 { 0 } else { modulo(value, unit) }
}

/// `round_nsint64([value], mode, unit)[0]` (`fields.pyx`): Cython's `//` and `%` floor.
///
/// # Errors
///
/// `ZeroDivisionError` for a zero `unit` (unless `value` is `NaT`), and
/// `OverflowError("value too large")` where the arithmetic leaves `int64`.
pub fn round_nsint64(value: i64, mode: RoundTo, unit: i64) -> PdResult<i64> {
    if value == NAT {
        return Ok(NAT);
    }
    if unit == 0 {
        return Err(PdError::new(
            "ZeroDivisionError",
            "integer division or modulo by zero",
        ));
    }
    // `_ceil_int64`; `unit - rem` stays within `int64` because `rem` has the sign of `unit`.
    let ceil = |v: i64| -> PdResult<i64> {
        let rem = rem_floor(v, unit);
        if rem == 0 {
            Ok(v)
        } else {
            v.checked_add(unit - rem).ok_or_else(value_too_large)
        }
    };
    let half = floor_div(unit, 2);
    match mode {
        RoundTo::MinusInfty => value
            .checked_sub(rem_floor(value, unit))
            .ok_or_else(value_too_large),
        RoundTo::PlusInfty => ceil(value),
        // `_rounddown_int64`: an odd unit has no tie.
        RoundTo::NearestHalfEven if unit % 2 != 0 => {
            ceil(value.checked_sub(half).ok_or_else(value_too_large)?)
        }
        // `_round_nearest_int64`.
        RoundTo::NearestHalfEven => {
            let rem = rem_floor(value, unit);
            let quotient = floor_div(value, unit);
            if rem > half || (rem == half && modulo(quotient, 2) != 0) {
                value.checked_add(unit - rem).ok_or_else(value_too_large)
            } else {
                value.checked_sub(rem).ok_or_else(value_too_large)
            }
        }
    }
}

impl Timestamp {
    /// `create_timestamp_from_ts(value, dts, tz, fold, reso)`.
    pub(crate) fn create(obj: TsObject) -> Timestamp {
        Timestamp {
            value: obj.value,
            reso: obj.reso,
            tz: obj.tz,
            fold: obj.fold,
            dts: obj.dts,
        }
    }

    /// `Timestamp._from_value_and_reso(value, reso, tz)`; `None` for `NaT`.
    ///
    /// # Errors
    ///
    /// `OutOfBoundsDatetime` where the wall time leaves the bounds of the resolution;
    /// first the `ValueError` of a `datetime.timezone` or `TzInfo` of a day or more
    /// ([`checked_zone`](crate::zone::checked_zone)).
    pub fn from_value_and_reso(
        value: i64,
        reso: Reso,
        tz: Option<&Zone>,
    ) -> PdResult<Option<Timestamp>> {
        // A zone Python cannot make is refused before anything else.
        tz.map(crate::zone::check_zone).transpose()?;
        if value == NAT {
            return Ok(None);
        }
        let mut obj = TsObject {
            dts: Dts::from_value(value, reso),
            value,
            tz: None,
            fold: 0,
            reso,
        };
        maybe_localize_tso(&mut obj, tz, reso)?;
        Ok(Some(Timestamp::create(obj)))
    }

    /// `pd.Timestamp(ts_input, tz=..., unit=..., nanosecond=..., fold=...)`; `None` for
    /// `NaT`.
    ///
    /// # Errors
    ///
    /// The `ValueError`s of the argument checks, `OutOfBoundsDatetime`, the errors of the
    /// parser and of the zone. `NotImplementedError` for a naive `Timestamp` input with
    /// `tz`, which goes through `Timestamp.replace` (not ported).
    pub fn new(input: &TsInput, args: &NewArgs) -> PdResult<Option<Timestamp>> {
        let explicit_tz_none = matches!(args.tz, Some(TzArg::None));
        let tz_arg = args.tz.clone().unwrap_or(TzArg::None);
        let mut input = input.clone();
        if let Some(fold) = args.fold {
            if fold != 0 && fold != 1 {
                return Err(PdError::value(
                    "Valid values for the fold argument are None, 0, or 1.",
                ));
            }
            let naive_datetime = matches!(&input, TsInput::DateTime(d) if d.dt.tz.is_none())
                || matches!(&input, TsInput::Timestamp(t) if t.tz.is_none());
            if !naive_datetime {
                return Err(PdError::value(
                    "Cannot pass fold with possibly unambiguous input: int, float, \
                     numpy.datetime64, str, or timezone-aware datetime-like. Pass naive \
                     datetime-like or build Timestamp from components.",
                ));
            }
            match &mut input {
                TsInput::DateTime(d) => d.dt.fold = u8::from(fold == 1),
                TsInput::Timestamp(_) => {
                    return Err(PdError::not_implemented(
                        "Timestamp(Timestamp, fold=...) goes through Timestamp.replace, which is not ported",
                    ));
                }
                _ => {}
            }
        }
        let tz_given = !matches!(tz_arg, TzArg::None);
        if let TsInput::Timestamp(ts) = &input
            && !tz_given
            && args.unit.is_none()
            && args.nanosecond.is_none()
        {
            return Ok(Some(ts.clone()));
        }
        if matches!(input, TsInput::Str(_)) && args.nanosecond.is_some() {
            return Err(PdError::value(
                "Cannot pass a date attribute keyword argument when passing a date string; \
                 'tz' is keyword-only",
            ));
        }
        let aware = match &input {
            TsInput::DateTime(d) => d.dt.tz.is_some(),
            TsInput::Timestamp(t) => t.tz.is_some(),
            _ => false,
        };
        if aware && tz_given {
            return Err(PdError::value(
                "Cannot pass a datetime or Timestamp with tzinfo with the tz parameter. Use \
                 tz_convert instead.",
            ));
        }
        let tz = maybe_get_tz(&tz_arg)?;
        if tz.is_some()
            && let TsInput::Timestamp(_) = &input
        {
            return Err(PdError::not_implemented(
                "Timestamp(naive Timestamp, tz=...) goes through Timestamp.replace, which is not ported",
            ));
        }
        let nanosecond = args.nanosecond.unwrap_or(0);
        if !(0..=999).contains(&nanosecond) {
            return Err(PdError::value("nanosecond must be in 0..999"));
        }
        let nanos = i32::try_from(nanosecond).unwrap_or(0);
        let obj = convert_to_tsobject(&input, tz.as_ref(), args.unit.as_deref(), nanos)?;
        if obj.value == NAT {
            return Ok(None);
        }
        if obj.tz.is_some() && explicit_tz_none {
            return Err(PdError::value(
                "Passed data is timezone-aware, incompatible with 'tz=None'.",
            ));
        }
        Ok(Some(Timestamp::create(obj)))
    }

    /// `Timestamp(datetime(..., tzinfo=tz, fold=fold))` for the fields of a `datetime`.
    ///
    /// # Errors
    ///
    /// The errors of the zone and `OutOfBoundsDatetime`.
    pub(crate) fn from_naive(
        naive: Naive,
        fold: u8,
        tz: Option<&Zone>,
    ) -> PdResult<Option<Timestamp>> {
        let mut fields = DtFields::of_datetime(&DateTime::new(naive, fold, None, DtClass::Stdlib));
        fields.tz = tz.cloned();
        let obj = convert_datetime_to_tsobject(&fields, None, 0, Reso::Us)?;
        if obj.value == NAT {
            return Ok(None);
        }
        Ok(Some(Timestamp::create(obj)))
    }

    /// `Timestamp.now(tz)`: `Timestamp(datetime.now(tz))` with the clock of the
    /// `eos-time` context.
    ///
    /// # Errors
    ///
    /// The errors of `maybe_get_tz` and of the clock.
    pub fn now(tz: &TzArg) -> PdResult<Option<Timestamp>> {
        let zone = match tz {
            TzArg::Str(_) => maybe_get_tz(tz)?,
            TzArg::None => None,
            TzArg::Zone(z) => Some(crate::zone::checked_zone(z)?),
            TzArg::Int(_) => {
                return Err(PdError::type_error(
                    "tzinfo argument must be None or of a tzinfo subclass, not type 'int'",
                ));
            }
        };
        let dt = datetime_now(zone.as_ref())?;
        let obj = convert_datetime_to_tsobject(&dt, None, 0, Reso::Us)?;
        if obj.value == NAT {
            return Ok(None);
        }
        Ok(Some(Timestamp::create(obj)))
    }

    /// `_value`.
    pub fn value(&self) -> i64 {
        self.value
    }

    /// `_creso`.
    pub fn reso(&self) -> Reso {
        self.reso
    }

    /// `unit`.
    pub fn unit(&self) -> &'static str {
        self.reso.abbrev()
    }

    /// `tz`.
    pub fn tz(&self) -> Option<&Zone> {
        self.tz.as_ref()
    }

    /// `fold`.
    pub fn fold(&self) -> u8 {
        self.fold
    }

    /// The wall-clock fields.
    pub fn dts(&self) -> &Dts {
        &self.dts
    }

    /// `year` (`_year`, any year of the resolution).
    pub fn year(&self) -> i64 {
        self.dts.year
    }

    /// `month`.
    pub fn month(&self) -> i32 {
        self.dts.month
    }

    /// `day`.
    pub fn day(&self) -> i32 {
        self.dts.day
    }

    /// `hour`.
    pub fn hour(&self) -> i32 {
        self.dts.hour
    }

    /// `minute`.
    pub fn minute(&self) -> i32 {
        self.dts.min
    }

    /// `second`.
    pub fn second(&self) -> i32 {
        self.dts.sec
    }

    /// `microsecond`.
    pub fn microsecond(&self) -> i32 {
        self.dts.us
    }

    /// `nanosecond`.
    pub fn nanosecond(&self) -> i32 {
        self.dts.ps / 1000
    }

    /// `weekday()` and `day_of_week` (`ccalendar.dayofweek`), 0 for Monday.
    pub fn weekday(&self) -> i64 {
        let days = ymd_to_days(self.dts.year, self.dts.month, self.dts.day).unwrap_or(0);
        modulo(days + 3, 7)
    }

    /// `value`: the value in nanoseconds.
    ///
    /// # Errors
    ///
    /// `OverflowError` beyond the nanosecond range.
    pub fn value_ns(&self) -> PdResult<i64> {
        crate::unit::convert_reso(self.value, self.reso, Reso::Ns, false).map_err(|_| {
            PdError::overflow(format!(
                "Cannot convert Timestamp to nanoseconds without overflow. Use \
                 `.asm8.view('i8')` to cast represent Timestamp in its own unit (here, {}).",
                self.unit()
            ))
        })
    }

    /// The year the `datetime` side holds: the year, or 1970/1972 (by leap year) outside
    /// 1..9999 (`create_timestamp_from_ts`).
    pub fn pass_year(&self) -> i64 {
        let year = self.dts.year;
        if (1..=9999).contains(&year) {
            year
        } else if is_leapyear(year) {
            1972
        } else {
            1970
        }
    }

    /// The `datetime` fields of the object (with [`pass_year`](Self::pass_year)).
    fn pass_naive(&self) -> Naive {
        Naive {
            year: self.pass_year(),
            month: self.dts.month.cast_unsigned(),
            day: self.dts.day.cast_unsigned(),
            hour: self.dts.hour.cast_unsigned(),
            minute: self.dts.min.cast_unsigned(),
            second: self.dts.sec.cast_unsigned(),
            microsecond: self.dts.us.cast_unsigned(),
        }
    }

    /// `toordinal()` as a `ZoneInfo` (and pendulum's `Timezone`) calls it on a subclass of
    /// `datetime` before it looks up the offset: it builds `datetime(self._year, ...)`,
    /// which fails outside 1..9999: its `ValueError` becomes `NotImplementedError`, the
    /// `OverflowError` of a year beyond a C `int` passes. Zones of a fixed offset do not
    /// call it.
    fn zone_ordinal_check(&self) -> PdResult<()> {
        if self.tz.as_ref().is_some_and(Zone::is_zoneinfo) {
            self.std_datetime().map_err(|err| {
                outside_stdlib(
                    err,
                    "toordinal not yet supported on Timestamps which are outside the range \
                     of Python's standard library. ",
                )
            })?;
        }
        Ok(())
    }

    /// `utcoffset()` (of the `datetime` fields).
    ///
    /// # Errors
    ///
    /// The errors of the zone, and for a `ZoneInfo` the `NotImplementedError` of
    /// `toordinal` outside the years 1..9999, or its `OverflowError` beyond a C `int`.
    pub fn utcoffset(&self) -> PdResult<Option<TimeDelta>> {
        match &self.tz {
            None => Ok(None),
            Some(zone) => {
                self.zone_ordinal_check()?;
                Ok(Some(zone.utcoffset(&self.pass_naive(), self.fold)?))
            }
        }
    }

    /// `dst()` (of the `datetime` fields).
    ///
    /// # Errors
    ///
    /// See [`utcoffset`](Self::utcoffset).
    pub fn dst(&self) -> PdResult<Option<TimeDelta>> {
        match &self.tz {
            None => Ok(None),
            Some(zone) => {
                self.zone_ordinal_check()?;
                zone.dst(&self.pass_naive(), self.fold)
            }
        }
    }

    /// `tzname()` (of the `datetime` fields).
    ///
    /// # Errors
    ///
    /// See [`utcoffset`](Self::utcoffset).
    pub fn tzname(&self) -> PdResult<Option<String>> {
        match &self.tz {
            None => Ok(None),
            Some(zone) => {
                self.zone_ordinal_check()?;
                Ok(zone.tzname(&self.pass_naive(), self.fold))
            }
        }
    }

    /// The `datetime(self._year, ..., self.tzinfo, fold=self.fold)` that `strftime`,
    /// `to_pydatetime` and friends build.
    fn std_datetime(&self) -> PdResult<DateTime> {
        let n = Naive::new(
            self.dts.year,
            i64::from(self.dts.month),
            i64::from(self.dts.day),
            i64::from(self.dts.hour),
            i64::from(self.dts.min),
            i64::from(self.dts.sec),
            i64::from(self.dts.us),
        )?;
        let tz = self.tz.as_ref().map(strftime_tz);
        Ok(DateTime::new(n, self.fold, tz, DtClass::Stdlib))
    }

    /// `to_pydatetime()`.
    ///
    /// # Errors
    ///
    /// `ValueError("year ... is out of range")` outside 1..9999.
    pub fn to_pydatetime(&self) -> PdResult<(Naive, u8, Option<Zone>)> {
        let dt = self.std_datetime()?;
        Ok((dt.n, self.fold, self.tz.clone()))
    }

    /// `date()`.
    ///
    /// # Errors
    ///
    /// `NotImplementedError` (from the `ValueError`) outside 1..9999, and the
    /// `OverflowError` of a year beyond a C `int`.
    pub fn date(&self) -> PdResult<Date> {
        Date::new(
            self.dts.year,
            i64::from(self.dts.month),
            i64::from(self.dts.day),
            DateClass::Stdlib,
        )
        .map_err(|err| {
            outside_stdlib(
                err.into(),
                "date not yet supported on Timestamps which are outside the range of \
                 Python's standard library. ",
            )
        })
    }

    /// `timestamp()`: `round(value / pps, 6)`.
    pub fn timestamp(&self) -> f64 {
        let ratio =
            eos_numeric::py::true_div_int(self.value, self.reso.per_second()).unwrap_or(f64::NAN);
        eos_numeric::py::round_digits(ratio, 6)
    }

    /// `isoformat(sep, timespec)` with the arguments as Python passes them.
    ///
    /// # Errors
    ///
    /// `TypeError` for a separator that is not one character, then `ValueError("embedded
    /// null character")` for a NUL in `timespec`, `ValueError("Unknown timespec value")`,
    /// and the errors of [`utcoffset`](Self::utcoffset).
    pub fn isoformat(&self, sep: &str, timespec: &str) -> PdResult<String> {
        let mut chars = sep.chars();
        let (Some(sep), None) = (chars.next(), chars.next()) else {
            return Err(PdError::type_error(
                "isoformat() argument 1 must be a unicode character, not str",
            ));
        };
        // Argument Clinic converts `timespec` with "s" after `sep`.
        if timespec.contains('\0') {
            return Err(PdError::value("embedded null character"));
        }
        self.isoformat_with(sep, Timespec::parse(timespec)?)
    }

    /// `isoformat(sep, timespec)` with checked arguments.
    ///
    /// # Errors
    ///
    /// The errors of [`utcoffset`](Self::utcoffset).
    pub fn isoformat_with(&self, sep: char, timespec: Timespec) -> PdResult<String> {
        let mut base = iso_naive(&self.dts, sep, timespec);
        if let Some(offset) = self.utcoffset()? {
            // The offset goes after the nanoseconds.
            base.push_str(&tz::format_offset(&offset, ":"));
        }
        Ok(base)
    }

    /// `str(ts)`: `isoformat(sep=" ")`.
    ///
    /// # Errors
    ///
    /// See [`isoformat`](Self::isoformat).
    pub fn str(&self) -> PdResult<String> {
        self.isoformat_with(' ', Timespec::Auto)
    }

    /// `_time_repr`.
    fn time_repr(&self) -> String {
        let d = &self.dts;
        let mut out = format!("{:02}:{:02}:{:02}", d.hour, d.min, d.sec);
        let nanos = self.nanosecond();
        if nanos != 0 {
            out.push_str(&format!(".{:09}", nanos + 1000 * d.us));
        } else if d.us != 0 {
            out.push_str(&format!(".{:06}", d.us));
        }
        out
    }

    /// `repr(ts)`.
    ///
    /// # Errors
    ///
    /// `NotImplementedError` for an aware timestamp outside 1..9999 (from `strftime`), the
    /// `OverflowError` of a year beyond a C `int`.
    pub fn repr(&self) -> PdResult<String> {
        let d = &self.dts;
        let mut stamp = format!(
            "{:04}-{:02}-{:02} {}",
            d.year,
            d.month,
            d.day,
            self.time_repr()
        );
        let mut zone_text = String::new();
        if let Some(zone) = &self.tz {
            stamp.push_str(&self.strftime("%z")?);
            let text = match zone.timezone_key() {
                TimezoneKey::Key(key) => key.to_owned(),
                TimezoneKey::Object(z) => z.str()?,
            };
            zone_text = format!(", tz='{text}'");
        }
        Ok(format!("Timestamp('{stamp}'{zone_text})"))
    }

    /// `strftime(format)`, with pandas' `%N` (nanoseconds).
    ///
    /// # Errors
    ///
    /// `NotImplementedError` outside 1..9999, the `OverflowError` of a year beyond a C
    /// `int`, and the errors of `datetime.strftime`.
    pub fn strftime(&self, format: &str) -> PdResult<String> {
        const NANO: &str = "^`NS`^";
        const PCT: &str = "^`PC`^";
        let fmt = format.replace("%%", PCT);
        let has_nano = fmt.contains("%N");
        let fmt = if has_nano {
            fmt.replace("%N", NANO)
        } else {
            fmt
        };
        let fmt = fmt.replace(PCT, "%%");
        let dt = self.std_datetime().map_err(|err| {
            outside_stdlib(
                err,
                "strftime not yet supported on Timestamps which are outside the range of \
                 Python's standard library. For now, please call the components you need \
                 (such as `.year` and `.month`) and construct your string from there.",
            )
        })?;
        let mut result = dt.strftime(&fmt)?;
        if has_nano {
            let nanos = self.dts.us * 1000 + self.nanosecond();
            result = result.replace(NANO, &format!("{nanos:09}"));
        }
        Ok(result)
    }

    /// `_as_creso(reso, round_ok)`.
    ///
    /// # Errors
    ///
    /// `OutOfBoundsDatetime` beyond the range of the new resolution, `ValueError` for a
    /// lossy conversion without `round_ok`.
    pub fn as_reso(&self, reso: Reso, round_ok: bool) -> PdResult<Timestamp> {
        if reso == self.reso {
            return Ok(self.clone());
        }
        let value =
            crate::unit::convert_reso(self.value, self.reso, reso, round_ok).map_err(|err| {
                if err.is_overflow_error() {
                    match self.str() {
                        Ok(text) => PdError::oob_datetime(format!(
                            "Cannot cast {text} to unit='{}' without overflow.",
                            reso.abbrev()
                        ))
                        .from_cause(err),
                        Err(e) => e,
                    }
                } else {
                    err
                }
            })?;
        Timestamp::from_value_and_reso(value, reso, self.tz.as_ref())?
            .ok_or_else(|| PdError::oob_datetime("NaT"))
    }

    /// `as_unit(unit, round_ok)`.
    ///
    /// # Errors
    ///
    /// The errors of [`dtype_unit`](crate::unit::dtype_unit) (numpy's `M8[{unit}]`), the
    /// `ValueError`s of `convert_reso` (months and years, the generic unit, a lossy
    /// conversion without `round_ok`), `OutOfBoundsDatetime` past `int64`, and
    /// `NotImplementedError` for a unit other than s, ms, us and ns, after the conversion.
    pub fn as_unit(&self, unit: &str, round_ok: bool) -> PdResult<Timestamp> {
        let npy = crate::unit::dtype_unit("M8", unit)?;
        if npy == self.reso.npy() {
            return Ok(self.clone());
        }
        let value = convert_to_npy(self.value, self.reso, npy, round_ok).map_err(|err| {
            if err.is_overflow_error() {
                match self.str() {
                    Ok(text) => PdError::oob_datetime(format!(
                        "Cannot cast {text} to unit='{}' without overflow.",
                        npy.abbrev()
                    ))
                    .from_cause(err),
                    Err(e) => e,
                }
            } else {
                err
            }
        })?;
        let Some(&reso) = Reso::ALL.iter().find(|r| r.npy() == npy) else {
            return Err(PdError::not_implemented(
                "Only resolutions 's', 'ms', 'us', 'ns' are supported.",
            ));
        };
        Timestamp::from_value_and_reso(value, reso, self.tz.as_ref())
            .map_err(|err| {
                if err.is_overflow_error() {
                    match self.str() {
                        Ok(text) => PdError::oob_datetime(format!(
                            "Cannot cast {text} to unit='{unit}' without overflow."
                        ))
                        .from_cause(err),
                        Err(e) => e,
                    }
                } else {
                    err
                }
            })?
            .ok_or_else(|| PdError::oob_datetime("NaT"))
    }

    /// `tz_localize(tz, ambiguous, nonexistent)` with the arguments as Python passes them.
    ///
    /// # Errors
    ///
    /// `ValueError` and `TypeError` for invalid `ambiguous` and `nonexistent`, `TypeError`
    /// for an aware timestamp and a zone, and the errors of [`tz_localize_to_utc_single`].
    pub fn tz_localize(
        &self,
        tz: &TzArg,
        ambiguous: &AmbiguousArg,
        nonexistent: &NonexistentArg,
    ) -> PdResult<Option<Timestamp>> {
        let (ambiguous, nonexistent) = localize_args(ambiguous, nonexistent)?;
        self.localize(tz, &ambiguous, &nonexistent)
    }

    /// `tz_localize` with checked arguments (a bool `ambiguous` as `Bools` of one).
    pub(crate) fn localize(
        &self,
        tz: &TzArg,
        ambiguous: &Ambiguous,
        nonexistent: &Nonexistent,
    ) -> PdResult<Option<Timestamp>> {
        let (value, zone) = if self.tz.is_none() {
            let zone = maybe_get_tz(tz)?;
            let value = tz_localize_to_utc_single(
                self.value,
                zone.as_ref(),
                ambiguous,
                nonexistent,
                self.reso,
            )?;
            if value == NAT && *ambiguous != Ambiguous::NaT && *nonexistent != Nonexistent::NaT {
                return Err(PdError::oob_datetime(format!(
                    "Out of bounds {} timestamp: {}",
                    self.reso.attrname(),
                    self.str()?
                )));
            }
            (value, zone)
        } else if matches!(tz, TzArg::None) {
            (
                tz_convert_from_utc_single(self.value, self.tz.as_ref(), self.reso)?,
                None,
            )
        } else {
            return Err(PdError::type_error(
                "Cannot localize tz-aware Timestamp, use tz_convert for conversions",
            ));
        };
        Timestamp::from_value_and_reso(value, self.reso, zone.as_ref())
    }

    /// `tz_convert(tz)`.
    ///
    /// # Errors
    ///
    /// `TypeError` for a naive timestamp, the errors of `maybe_get_tz` and of the zone.
    pub fn tz_convert(&self, tz: &TzArg) -> PdResult<Option<Timestamp>> {
        if self.tz.is_none() {
            return Err(PdError::type_error(
                "Cannot convert tz-naive Timestamp, use tz_localize to localize",
            ));
        }
        let zone = maybe_get_tz(tz)?;
        Timestamp::from_value_and_reso(self.value, self.reso, zone.as_ref())
    }

    /// `_maybe_convert_value_to_local()`: `pydatetime_to_dtstruct(self)` reads the
    /// `datetime` fields, so the year is [`pass_year`](Self::pass_year).
    fn local_value(&self) -> PdResult<i64> {
        match &self.tz {
            Some(zone) if !zone.is_utc() => {
                let mut dts = self.dts;
                dts.year = self.pass_year();
                dts.ps = 0;
                Ok(dts
                    .to_value(self.reso)?
                    .wrapping_add(i64::from(self.nanosecond())))
            }
            _ => Ok(self.value),
        }
    }

    /// `normalize()`: midnight of the wall-clock day, localized again.
    ///
    /// # Errors
    ///
    /// `ValueError` where the arithmetic overflows and the errors of `tz_localize`.
    pub fn normalize(&self) -> PdResult<Option<Timestamp>> {
        let local = self.local_value()?;
        let ppd = self.reso.per_day();
        let normalized = local.checked_sub(modulo(local, ppd)).ok_or_else(|| {
            PdError::value("Cannot normalize Timestamp without integer overflow")
                .from_cause(value_too_large())
        })?;
        let Some(ts) = Timestamp::from_value_and_reso(normalized, self.reso, None)? else {
            return Ok(None);
        };
        let tz = match &self.tz {
            Some(z) => TzArg::Zone(z.clone()),
            None => TzArg::None,
        };
        ts.localize(&tz, &Ambiguous::Raise, &Nonexistent::Raise)
    }

    /// `_round(freq, mode, ambiguous, nonexistent)`: `floor`, `ceil` and `round` to an
    /// offset of fixed length.
    ///
    /// # Errors
    ///
    /// The errors of `to_offset`, `ValueError` for a frequency of length zero,
    /// `OutOfBoundsDatetime` where the result overflows, and the errors of
    /// `tz_localize`.
    pub fn round_to(
        &self,
        freq: &crate::offsets::Offset,
        mode: RoundTo,
        ambiguous: &AmbiguousArg,
        nonexistent: &NonexistentArg,
    ) -> PdResult<Option<Timestamp>> {
        let nanos = crate::offsets::unit_for_round(freq, self.reso)?;
        if nanos == 0 {
            if freq.nanos()? == 0 {
                return Err(PdError::value("Division by zero in rounding"));
            }
            return Ok(Some(self.clone()));
        }
        let value = if self.tz.is_some() {
            tz_convert_from_utc_single(self.value, self.tz.as_ref(), self.reso)?
        } else {
            self.value
        };
        let rounded = round_nsint64(value, mode, nanos).map_err(|err| match self.str() {
            Ok(text) => PdError::oob_datetime(format!(
                "Cannot round {text} to freq={} without overflow",
                freq.repr()
            ))
            .from_cause(err),
            Err(e) => e,
        })?;
        let Some(result) = Timestamp::from_value_and_reso(rounded, self.reso, None)? else {
            return Ok(None);
        };
        match &self.tz {
            Some(zone) => result.tz_localize(&TzArg::Zone(zone.clone()), ambiguous, nonexistent),
            None => Ok(Some(result)),
        }
    }

    /// `self + other` for a `Timedelta` (elapsed time).
    ///
    /// # Errors
    ///
    /// `OutOfBoundsDatetime` past the range of the resolution.
    pub fn add_timedelta(&self, other: &Timedelta) -> PdResult<Option<Timestamp>> {
        let (left, right) = if self.reso < other.reso() {
            (self.as_reso(other.reso(), true)?, other.clone())
        } else if self.reso > other.reso() {
            (self.clone(), other.as_reso(self.reso, true)?)
        } else {
            (self.clone(), other.clone())
        };
        let attrname = left.reso.attrname();
        let Some(new_value) = left.value.checked_add(right.value()) else {
            let exact = i128::from(left.value) + i128::from(right.value());
            return Err(PdError::oob_datetime(format!(
                "Out of bounds {attrname} timestamp: {exact}"
            ))
            .from_cause(value_too_large()));
        };
        if new_value == NAT {
            return Err(PdError::oob_datetime(format!(
                "Out of bounds {attrname} timestamp: {new_value}"
            )));
        }
        Timestamp::from_value_and_reso(new_value, left.reso, left.tz.as_ref())
    }

    /// `self - other` for a `Timedelta`: `self + (-other)`.
    ///
    /// # Errors
    ///
    /// The errors of the negation and of [`add_timedelta`](Self::add_timedelta).
    pub fn sub_timedelta(&self, other: &Timedelta) -> PdResult<Option<Timestamp>> {
        self.add_timedelta(&other.neg()?)
    }

    /// `self - other` for two timestamps: the elapsed `Timedelta`.
    ///
    /// # Errors
    ///
    /// `TypeError` for a naive and an aware operand, `OutOfBoundsDatetime` where the
    /// difference does not fit.
    pub fn sub_timestamp(&self, other: &Timestamp) -> PdResult<Option<Timedelta>> {
        if self.tz.is_none() != other.tz.is_none() {
            return Err(PdError::type_error(
                "Cannot subtract tz-naive and tz-aware datetime-like objects.",
            ));
        }
        let wrap = |err: PdError| {
            PdError::oob_datetime(
                "Result is too large for pandas.Timedelta. Convert inputs to \
                 datetime.datetime with 'Timestamp.to_pydatetime()' before subtracting.",
            )
            .from_cause(err)
        };
        // `_as_creso` errors are raised as they are, outside the `try`.
        let (left, right) = if self.reso < other.reso {
            (self.as_reso(other.reso, true)?, other.clone())
        } else if self.reso > other.reso {
            (self.clone(), other.as_reso(self.reso, true)?)
        } else {
            (self.clone(), other.clone())
        };
        // A Python int difference, converted to int64 by `_from_value_and_reso`.
        let Ok(res) = i64::try_from(i128::from(left.value) - i128::from(right.value)) else {
            return Err(wrap(PdError::overflow(
                "Python int too large to convert to C long",
            )));
        };
        if res == NAT {
            return Err(wrap(PdError::oob_timedelta(
                "Result is not representable as a pandas.Timedelta.",
            )));
        }
        Timedelta::from_value_and_reso(res, left.reso)
            .map(Some)
            .map_err(wrap)
    }

    /// `self <op> other` (`other` `None`: `NaT`).
    ///
    /// # Errors
    ///
    /// `TypeError` for an ordering of a naive and an aware timestamp.
    pub fn compare(&self, other: Option<&Timestamp>, op: CmpOp) -> PdResult<bool> {
        let Some(other) = other else {
            return Ok(op == CmpOp::Ne);
        };
        if self.tz.is_none() != other.tz.is_none() {
            return match op {
                // Both sides return NotImplemented: Python compares identities.
                CmpOp::Eq => Ok(false),
                CmpOp::Ne => Ok(true),
                _ => Err(PdError::type_error(
                    "Cannot compare tz-naive and tz-aware timestamps",
                )),
            };
        }
        if self.reso == other.reso {
            return Ok(op.holds(self.value.cmp(&other.value)));
        }
        let a = Dts::from_value(self.value, self.reso);
        let b = Dts::from_value(other.value, other.reso);
        Ok(op.holds(a.cmp(&b)))
    }

    /// The instant in nanoseconds since 1970-01-01 UTC (for a naive value, wall time),
    /// exact in every unit.
    pub fn instant_nanoseconds(&self) -> i128 {
        i128::from(self.value) * i128::from(self.reso.nanos_per_unit())
    }

    /// The key of `hash(ts)`.
    ///
    /// # Errors
    ///
    /// The errors of the zone's `utcoffset`.
    pub fn hash_key(&self) -> PdResult<HashKey> {
        if self.nanosecond() != 0 || !(1..=9999).contains(&self.dts.year) {
            return Ok(HashKey::Int(int_hash(self.value)));
        }
        let naive = self.pass_naive();
        match &self.tz {
            None => Ok(HashKey::Naive(naive)),
            Some(zone) => {
                let offset = zone.utcoffset(&naive, 0)?;
                let days = ymd_to_days(
                    naive.year,
                    naive.month.cast_signed(),
                    naive.day.cast_signed(),
                )
                .unwrap_or(0);
                let local_us = (i128::from(days) * 86_400
                    + i128::from(naive.hour) * 3600
                    + i128::from(naive.minute) * 60
                    + i128::from(naive.second))
                    * 1_000_000
                    + i128::from(naive.microsecond);
                Ok(HashKey::Aware(local_us - offset.total_microseconds()))
            }
        }
    }
}

/// `except ValueError as err: raise NotImplementedError(message) from err` of the methods
/// that build `datetime(self._year, ...)`; other errors (the `OverflowError` of a year
/// beyond a C `int`) pass.
fn outside_stdlib(err: PdError, message: &str) -> PdError {
    if err.is_value_error() {
        PdError::not_implemented(message).from_cause(err)
    } else {
        err
    }
}

/// The `eos-time` zone that answers `utcoffset` and `tzname` like `zone` in `strftime`.
pub(crate) fn strftime_tz(zone: &Zone) -> Tz {
    match zone {
        Zone::Py(tz) => tz.clone(),
        Zone::DateutilOffset(o) => tz::std_timezone(
            TimeDelta::from_microseconds(i128::from(o.offset) * 1_000_000)
                .unwrap_or(TimeDelta::ZERO),
            Some(o.name.clone().unwrap_or_default()),
        ),
    }
}

pub use crate::unit::datetime64_unit;

/// `convert_reso(value, from_reso, to_reso, round_ok)` to any numpy unit (`as_unit`).
///
/// # Errors
///
/// The `ValueError`s of `get_conversion_factor`, `ValueError("Cannot losslessly convert
/// units")`, and `OverflowError("result would overflow")` past `int64`.
pub(crate) fn convert_to_npy(value: i64, from: Reso, to: NpyUnit, round_ok: bool) -> PdResult<i64> {
    let from = from.npy();
    if to == from {
        Ok(value)
    } else if to < from {
        let mult = conversion_factor(to, from)?;
        if modulo(value, mult) > 0 && !round_ok {
            return Err(PdError::value("Cannot losslessly convert units"));
        }
        Ok(floor_div(value, mult))
    } else {
        let mult = conversion_factor(from, to)?;
        let limit = i64::MAX / mult;
        if value > limit || value < -limit {
            return Err(PdError::overflow("result would overflow"));
        }
        Ok(value * mult)
    }
}

/// `datetime.now(tz)` with the clock of the `eos-time` context, as the fields of a
/// `datetime`.
pub(crate) fn datetime_now(zone: Option<&Zone>) -> PdResult<DtFields> {
    match zone {
        None => {
            let (naive, fold) = eos_time::datetime::naive_now_fold()?;
            Ok(DtFields::of_datetime(&DateTime::new(
                naive,
                fold,
                None,
                DtClass::Stdlib,
            )))
        }
        Some(zone) => {
            let us = eos_time::context::now_us();
            let (seconds, micro) = floor_divmod(us, 1_000_000);
            let (days, rest) = floor_divmod(seconds, 86_400);
            let (year, month, day) = days_to_ymd(days);
            let utc = Naive::new(
                year,
                i64::from(month),
                i64::from(day),
                rest / 3600,
                rest % 3600 / 60,
                rest % 60,
                micro,
            )?;
            let (local, fold) = zone.fromutc(&utc)?;
            let mut fields =
                DtFields::of_datetime(&DateTime::new(local, fold, None, DtClass::Stdlib));
            fields.tz = Some(zone.clone());
            Ok(fields)
        }
    }
}

impl PartialEq for Timestamp {
    fn eq(&self, other: &Self) -> bool {
        self.tz.is_some() == other.tz.is_some()
            && self.instant_nanoseconds() == other.instant_nanoseconds()
    }
}

impl Eq for Timestamp {}

impl Hash for Timestamp {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.tz.is_some().hash(state);
        self.instant_nanoseconds().hash(state);
    }
}

impl PartialOrd for Timestamp {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        (self.tz.is_some() == other.tz.is_some())
            .then(|| self.instant_nanoseconds().cmp(&other.instant_nanoseconds()))
    }
}
