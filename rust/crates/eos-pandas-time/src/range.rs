//! `pd.date_range` of pandas 3.1.1 (`core/indexes/datetimes.py`, `DatetimeArray.
//! _generate_range`, `core/arrays/_ranges.py`) for the frequencies of fixed length
//! (`Tick`, a `Timedelta`) and `Day`, and for `freq=None` (numpy's `linspace`).
//!
//! Offsets of calendar length (`MS`, `W`, `B`, ...) fail in `to_offset` with the typed
//! `NotImplementedError` of [`crate::offsets`]; `DateOffset` as a frequency is a typed
//! `NotImplementedError` here.

use crate::error::{PdError, PdResult};
use crate::index::DatetimeIndex;
use crate::offsets::{Offset, TickUnit, delta_to_tick, to_offset};
use crate::timedelta::{PyNum, TdInput, Timedelta};
use crate::timestamp::{AmbiguousArg, NewArgs, NonexistentArg, Timestamp, TsInput};
use crate::unit::{NAT, Reso};
use crate::zone::{
    Ambiguous, Nonexistent, TzArg, Zone, maybe_get_tz, tz_compare, tz_localize_to_utc,
};

/// The most values a range may hold: beyond, numpy's allocation would depend on the
/// memory of the machine.
pub const MAX_RANGE_LEN: i128 = 100_000_000;

/// An endpoint (`start` or `end`) as Python passes it.
#[derive(Clone, Debug)]
pub enum Endpoint {
    /// The `pd.NaT` object.
    NaT,
    /// Anything `Timestamp()` takes.
    Value(TsInput),
}

/// `periods` as Python passes it.
#[derive(Clone, Copy, Debug)]
pub enum Periods {
    /// An `int`.
    Int(i64),
    /// A `float` (refused).
    Float(f64),
    /// A `bool` (refused).
    Bool(bool),
}

/// `freq` as Python passes it.
#[derive(Clone, Debug)]
pub enum Freq {
    /// A frequency string (`"15min"`).
    Str(String),
    /// A `Timedelta`.
    Timedelta(Timedelta),
    /// An offset.
    Offset(Offset),
}

/// The arguments of `pd.date_range`.
#[derive(Clone, Debug)]
pub struct DateRange {
    /// `start` (`None`: not given).
    pub start: Option<Endpoint>,
    /// `end`.
    pub end: Option<Endpoint>,
    /// `periods`.
    pub periods: Option<Periods>,
    /// `freq`.
    pub freq: Option<Freq>,
    /// `tz`.
    pub tz: TzArg,
    /// `normalize`.
    pub normalize: bool,
    /// `inclusive`.
    pub inclusive: String,
    /// `unit`.
    pub unit: Option<String>,
    /// `ambiguous`.
    pub ambiguous: AmbiguousArg,
    /// `nonexistent`.
    pub nonexistent: NonexistentArg,
}

impl Default for DateRange {
    fn default() -> Self {
        DateRange {
            start: None,
            end: None,
            periods: None,
            freq: None,
            tz: TzArg::None,
            normalize: false,
            inclusive: "both".to_owned(),
            unit: None,
            ambiguous: AmbiguousArg::default(),
            nonexistent: NonexistentArg::default(),
        }
    }
}

fn three_of_four() -> PdError {
    PdError::value(
        "Of the four parameters: start, end, periods, and freq, exactly three must be specified",
    )
}

fn endpoint_nat() -> PdError {
    PdError::value("Neither `start` nor `end` can be NaT")
}

/// `Timestamp(value)`; `None` for `NaT`.
fn timestamp(input: &TsInput) -> PdResult<Option<Timestamp>> {
    Timestamp::new(input, &NewArgs::default())
}

/// `to_offset(freq)`.
fn offset_of(freq: &Freq) -> PdResult<Offset> {
    match freq {
        Freq::Str(text) => to_offset(text),
        Freq::Timedelta(td) => delta_to_tick(td),
        Freq::Offset(o) => Ok(o.clone()),
    }
}

/// The resolution a `Tick` needs (`freq._creso`), where it is finer than seconds.
fn tick_reso(offset: &Offset) -> Option<Reso> {
    match offset {
        Offset::Tick(TickUnit::Milli, _) => Some(Reso::Ms),
        Offset::Tick(TickUnit::Micro, _) => Some(Reso::Us),
        Offset::Tick(TickUnit::Nano, _) => Some(Reso::Ns),
        _ => None,
    }
}

/// An endpoint as a `Timestamp` (`None`: not given), refusing `NaT`.
fn endpoint(point: Option<&Endpoint>) -> PdResult<Option<Timestamp>> {
    match point {
        None => Ok(None),
        Some(Endpoint::NaT) => Err(endpoint_nat()),
        Some(Endpoint::Value(input)) => match timestamp(input)? {
            Some(ts) => Ok(Some(ts)),
            None => Err(endpoint_nat()),
        },
    }
}

/// `pd.date_range(...)`.
///
/// # Errors
///
/// What pandas raises for the arguments, the errors of `Timestamp()`, `to_offset`,
/// `as_unit` and `tz_localize`, and `NotImplementedError` for an offset of calendar
/// length, for a range of more than [`MAX_RANGE_LEN`] values and for values beyond int64.
pub fn date_range(args: &DateRange) -> PdResult<DatetimeIndex> {
    let mut freq = args.freq.clone();
    if freq.is_none() && (args.periods.is_none() || args.start.is_none() || args.end.is_none()) {
        freq = Some(Freq::Str("D".to_owned()));
    }
    let freq = freq.as_ref().map(offset_of).transpose()?;
    if matches!(args.start, Some(Endpoint::NaT)) || matches!(args.end, Some(Endpoint::NaT)) {
        return Err(endpoint_nat());
    }
    let mut start = None;
    let mut end = None;
    let unit = match &args.unit {
        Some(unit) => unit.clone(),
        None => {
            // `Timestamp(start).unit`: `NaT` has no `unit` (pandas raises AttributeError).
            let not_nat = |ts: Option<Timestamp>| {
                ts.ok_or_else(|| {
                    PdError::not_implemented(
                        "an endpoint that is NaT without unit= (pandas raises AttributeError)",
                    )
                })
            };
            let s = match &args.start {
                Some(Endpoint::Value(i)) => Some(not_nat(timestamp(i)?)?),
                _ => None,
            };
            let e = match &args.end {
                Some(Endpoint::Value(i)) => Some(not_nat(timestamp(i)?)?),
                _ => None,
            };
            let mut reso = match (&s, &e) {
                (Some(a), Some(b)) => a.reso().max(b.reso()),
                (Some(a), None) => a.reso(),
                (None, Some(b)) => b.reso(),
                (None, None) => return Err(three_of_four()),
            };
            start = s;
            end = e;
            if let Some(tick) = freq.as_ref().and_then(tick_reso) {
                reso = reso.max(tick);
            }
            reso.abbrev().to_owned()
        }
    };
    generate_range(args, start, end, freq.as_ref(), &unit)
}

/// `DatetimeArray._generate_range`.
fn generate_range(
    args: &DateRange,
    start: Option<Timestamp>,
    end: Option<Timestamp>,
    freq: Option<&Offset>,
    unit: &str,
) -> PdResult<DatetimeIndex> {
    let periods = match args.periods {
        None => None,
        Some(Periods::Int(n)) => Some(n),
        Some(Periods::Float(f)) => {
            return Err(PdError::type_error(format!(
                "periods must be an integer, got {}",
                eos_numeric::pyfmt::float_repr(f)
            )));
        }
        Some(Periods::Bool(b)) => {
            return Err(PdError::type_error(format!(
                "periods must be an integer, got {}",
                if b { "True" } else { "False" }
            )));
        }
    };
    let given = [
        args.start.is_some(),
        args.end.is_some(),
        periods.is_some(),
        freq.is_some(),
    ];
    if given.iter().filter(|&&g| g).count() != 3 {
        return Err(three_of_four());
    }
    let start = match start {
        Some(ts) => Some(ts),
        None => endpoint(args.start.as_ref())?,
    };
    let end = match end {
        Some(ts) => Some(ts),
        None => endpoint(args.end.as_ref())?,
    };
    let Some(reso) = Reso::from_abbrev(unit) else {
        return Err(PdError::value(
            "'unit' must be one of 's', 'ms', 'us', 'ns'",
        ));
    };
    let mut start = start.map(|ts| ts.as_unit(unit, false)).transpose()?;
    let mut end = end.map(|ts| ts.as_unit(unit, false)).transpose()?;
    let (left_inclusive, right_inclusive) = match args.inclusive.as_str() {
        "both" => (true, true),
        "left" => (true, false),
        "right" => (false, true),
        "neither" => (false, false),
        _ => {
            return Err(PdError::value(
                "Inclusive has to be either 'both', 'neither', 'left' or 'right'",
            ));
        }
    };
    if args.normalize {
        start = start.map(|ts| ts.normalize()).transpose()?.flatten();
        end = end.map(|ts| ts.normalize()).transpose()?.flatten();
    }
    let tz = infer_tz(start.as_ref(), end.as_ref(), &args.tz)?;
    let tick_like = freq.is_none_or(|f| matches!(f, Offset::Tick(..)));
    // From here an endpoint may be `NaT` (a wall time localized with "NaT"): pandas goes
    // on with it, its `_value` is `NPY_NAT` and its `tz` is `None`.
    let mut start: Option<Option<Timestamp>> = start.map(Some);
    let mut end: Option<Option<Timestamp>> = end.map(Some);
    let map_point = |point: Option<Option<Timestamp>>,
                     f: &dyn Fn(Timestamp) -> PdResult<Option<Timestamp>>|
     -> PdResult<Option<Option<Timestamp>>> {
        match point {
            Some(Some(t)) => Ok(Some(f(t)?)),
            other => Ok(other),
        }
    };
    if let Some(zone) = &tz {
        // `_maybe_localize_point`: `infer` becomes `False`; a naive point is localized to
        // the zone for a `Tick` (or no frequency), and to `tz=None` for `Day`, which
        // checks `ambiguous` and `nonexistent` before any wall time is.
        let ambiguous = match &args.ambiguous {
            AmbiguousArg::Str(text) if text == "infer" => AmbiguousArg::Bool(false),
            other => other.clone(),
        };
        let localize = |t: Timestamp| -> PdResult<Option<Timestamp>> {
            if t.tz().is_some() {
                return Ok(Some(t));
            }
            let target = if tick_like {
                TzArg::Zone(zone.clone())
            } else {
                TzArg::None
            };
            t.tz_localize(&target, &ambiguous, &args.nonexistent)
        };
        start = map_point(start, &localize)?;
        end = map_point(end, &localize)?;
    }
    let value = |p: &Option<Timestamp>| p.as_ref().map_or(NAT, Timestamp::value);
    let mut values = match freq {
        Some(offset) => {
            let naive = |t: Timestamp| -> PdResult<Option<Timestamp>> {
                if !tick_like && t.tz().is_some() {
                    t.tz_localize(
                        &TzArg::None,
                        &AmbiguousArg::default(),
                        &NonexistentArg::default(),
                    )
                } else {
                    Ok(Some(t))
                }
            };
            start = map_point(start, &naive)?;
            end = map_point(end, &naive)?;
            let mut values = regular_range(
                start.as_ref().map(value),
                end.as_ref().map(value),
                periods,
                offset,
                reso,
            )?;
            let endpoint_tz = match (&start, &end) {
                (Some(s), _) => s.as_ref().and_then(|t| t.tz().cloned()),
                (None, Some(e)) => e.as_ref().and_then(|t| t.tz().cloned()),
                (None, None) => None,
            };
            if let (Some(zone), None) = (&tz, endpoint_tz) {
                if !zone.is_utc() {
                    let ambiguous = ambiguous_for(&args.ambiguous, values.len());
                    // `tz_localize_to_utc` checks `nonexistent` after its fast path for
                    // no values and after the length of a bool array `ambiguous`, whose
                    // error it raises first.
                    let wrong_length =
                        matches!(&ambiguous, Ambiguous::Bools(f) if f.len() != values.len());
                    let nonexistent = if values.is_empty() || wrong_length {
                        Nonexistent::Raise
                    } else {
                        nonexistent_for(&args.nonexistent)?
                    };
                    values =
                        tz_localize_to_utc(&values, Some(zone), &ambiguous, &nonexistent, reso)?;
                }
                let relocalize = |t: Timestamp| -> PdResult<Option<Timestamp>> {
                    t.tz_localize(
                        &TzArg::Zone(zone.clone()),
                        &args.ambiguous,
                        &args.nonexistent,
                    )
                };
                start = map_point(start, &relocalize)?;
                end = map_point(end, &relocalize)?;
            }
            values
        }
        None => {
            let (Some(s), Some(e), Some(n)) = (&start, &end, periods) else {
                return Err(three_of_four());
            };
            linspace_range(value(s), value(e), n)?
        }
    };
    // `start == end`: `NaT` equals nothing.
    let same = matches!((&start, &end), (Some(Some(s)), Some(Some(e))) if s == e);
    if same {
        if !left_inclusive || !right_inclusive {
            values = values
                .get(1..values.len().saturating_sub(1))
                .unwrap_or_default()
                .to_vec();
        }
    } else if !left_inclusive || !right_inclusive {
        let start_i8 = start
            .as_ref()
            .map(value)
            .or(values.first().copied())
            .unwrap_or(0);
        let end_i8 = end
            .as_ref()
            .map(value)
            .or(values.last().copied())
            .unwrap_or(0);
        if !left_inclusive && values.first() == Some(&start_i8) {
            values.remove(0);
        }
        if !right_inclusive && values.last() == Some(&end_i8) {
            values.pop();
        }
    }
    Ok(DatetimeIndex::new(values, reso, tz))
}

/// `_infer_tz_from_endpoints(start, end, tz)`.
fn infer_tz(
    start: Option<&Timestamp>,
    end: Option<&Timestamp>,
    tz: &TzArg,
) -> PdResult<Option<Zone>> {
    let inferred = match (start, end) {
        (Some(s), Some(e)) => {
            if !tz_compare(s.tz(), e.tz()) {
                let show = |z: Option<&Zone>| z.map_or(Ok("None".to_owned()), Zone::str);
                return Err(PdError::type_error(
                    "Start and end cannot both be tz-aware with different timezones",
                )
                .from_cause(PdError::new(
                    "AssertionError",
                    format!(
                        "Inputs must both have the same timezone, {} != {}",
                        show(s.tz())?,
                        show(e.tz())?
                    ),
                )));
            }
            s.tz().cloned()
        }
        (Some(s), None) => s.tz().cloned(),
        (None, Some(e)) => e.tz().cloned(),
        (None, None) => None,
    };
    let inferred = match inferred {
        Some(z) => maybe_get_tz(&TzArg::Zone(z))?,
        None => None,
    };
    let tz = maybe_get_tz(tz)?;
    match (tz, inferred) {
        (Some(t), Some(i)) => {
            if tz_compare(Some(&i), Some(&t)) {
                Ok(Some(t))
            } else {
                Err(PdError::new(
                    "AssertionError",
                    "Inferred time zone not equal to passed time zone",
                ))
            }
        }
        (None, inferred) => Ok(inferred),
        (Some(t), None) => Ok(Some(t)),
    }
}

fn ambiguous_for(arg: &AmbiguousArg, n: usize) -> Ambiguous {
    match arg {
        AmbiguousArg::Bool(b) => Ambiguous::Bools(vec![*b; n]),
        AmbiguousArg::List(flags) => Ambiguous::Bools(flags.clone()),
        AmbiguousArg::Str(s) if s == "infer" => Ambiguous::Infer,
        AmbiguousArg::Str(s) if s == "NaT" => Ambiguous::NaT,
        AmbiguousArg::Str(_) => Ambiguous::Raise,
    }
}

/// The `nonexistent` of `tz_localize_to_utc`.
///
/// # Errors
///
/// Its `ValueError` for a value other than `"NaT"`, `"shift_forward"`,
/// `"shift_backward"`, `"raise"` and a timedelta.
fn nonexistent_for(arg: &NonexistentArg) -> PdResult<Nonexistent> {
    Ok(match arg {
        NonexistentArg::Timedelta(td) => Nonexistent::Shift(td.clone()),
        NonexistentArg::Str(s) if s == "NaT" => Nonexistent::NaT,
        NonexistentArg::Str(s) if s == "shift_forward" => Nonexistent::ShiftForward,
        NonexistentArg::Str(s) if s == "shift_backward" => Nonexistent::ShiftBackward,
        NonexistentArg::Str(s) if s == "raise" => Nonexistent::Raise,
        NonexistentArg::Str(_) | NonexistentArg::Other(_) => {
            return Err(PdError::value(
                "nonexistent must be one of {'NaT', 'raise', 'shift_forward', \
                 'shift_backward'} or a timedelta object",
            ));
        }
    })
}

/// `generate_regular_range(start, end, periods, freq, unit)`.
fn regular_range(
    start: Option<i64>,
    end: Option<i64>,
    periods: Option<i64>,
    freq: &Offset,
    reso: Reso,
) -> PdResult<Vec<i64>> {
    let td = match freq {
        Offset::Day(n) => Timedelta::new(
            &TdInput::Kwargs(vec![("days".to_owned(), PyNum::int(*n))]),
            None,
        )?
        .ok_or_else(|| PdError::value("Timedelta(days=n) is NaT"))?,
        Offset::Tick(..) => Timedelta::from_offset(freq)?,
        Offset::DateOffset { .. } => {
            return Err(PdError::not_implemented(
                "date_range with a DateOffset as the frequency is not ported",
            ));
        }
    };
    let td = td.as_unit(reso.abbrev(), false).map_err(|err| {
        PdError::value(format!(
            "freq={} is incompatible with unit={}. Use a lower freq or a higher unit instead.",
            freq.repr(),
            reso.abbrev()
        ))
        .from_cause(err)
    })?;
    let stride = i128::from(td.value());
    let (b, e) = match (start, end, periods) {
        (Some(s), Some(e), None) => {
            if stride == 0 {
                return Err(PdError::new(
                    "ZeroDivisionError",
                    "integer division or modulo by zero",
                ));
            }
            let b = i128::from(s);
            let span = i128::from(e) - b;
            // `b + (iend - b) // stride * stride + stride // 2 + 1`: Python's floor
            // division, for a negative stride too.
            (
                b,
                b + floor_div(span, stride) * stride + floor_div(stride, 2) + 1,
            )
        }
        (Some(s), _, Some(n)) => {
            let b = i128::from(s);
            (b, overflow_safe(b, n, stride, "start")?)
        }
        (None, Some(e), Some(n)) => {
            let e = i128::from(e) + stride;
            (overflow_safe(e, n, stride, "end")?, e)
        }
        _ => {
            return Err(PdError::value(
                "at least 'start' or 'end' should be specified if a 'period' is given.",
            ));
        }
    };
    int_range(b, e, stride)
}

/// `range_to_ndarray(range(b, e, stride))`.
fn int_range(b: i128, e: i128, stride: i128) -> PdResult<Vec<i64>> {
    if stride == 0 {
        return Err(PdError::value("range() arg 3 must not be zero"));
    }
    let len = if stride > 0 {
        if e > b { (e - b - 1) / stride + 1 } else { 0 }
    } else if b > e {
        (b - e - 1) / -stride + 1
    } else {
        0
    };
    if len > MAX_RANGE_LEN {
        return Err(PdError::not_implemented(format!(
            "a range of {len} values: the allocation depends on the memory of the machine"
        )));
    }
    let mut out = Vec::new();
    let mut v = b;
    for _ in 0..len {
        out.push(i64::try_from(v).map_err(|_| {
            PdError::not_implemented("a range with values beyond int64 is not ported")
        })?);
        v += stride;
    }
    Ok(out)
}

/// `_generate_range_overflow_safe(endpoint, periods, stride, side)`.
fn overflow_safe(endpoint: i128, periods: i64, stride: i128, side: &str) -> PdResult<i128> {
    let oob = || {
        PdError::oob_datetime(format!(
            "Cannot generate range with {side}={endpoint} and periods={periods}"
        ))
    };
    let i64max = i128::from(i64::MAX);
    let Ok(uperiods) = u64::try_from(periods) else {
        return Err(PdError::overflow(format!(
            "Python integer {periods} out of bounds for uint64"
        )));
    };
    let addend = u128::from(uperiods) * stride.unsigned_abs();
    if addend > u128::from(u64::MAX) {
        return Err(oob().from_cause(PdError::new(
            "FloatingPointError",
            "overflow encountered in scalar multiply",
        )));
    }
    if addend <= i64max.unsigned_abs() {
        return overflow_safe_signed(endpoint, periods, stride, side);
    }
    if (endpoint > 0 && side == "start" && stride > 0)
        || (endpoint < 0 && 0 < stride && side == "end")
    {
        return Err(oob());
    }
    if side == "end" && endpoint - stride <= i64max && i64max < endpoint {
        return overflow_safe(endpoint - stride, periods - 1, stride, side);
    }
    let mid_periods = periods / 2;
    let remaining = periods - mid_periods;
    if !(0 < remaining && remaining < periods) {
        return Err(PdError::new(
            "AssertionError",
            format!("({remaining}, {periods}, {endpoint}, {stride})"),
        ));
    }
    let midpoint = overflow_safe(endpoint, mid_periods, stride, side)?;
    overflow_safe(midpoint, remaining, stride, side)
}

/// `_generate_range_overflow_safe_signed`.
fn overflow_safe_signed(endpoint: i128, periods: i64, stride: i128, side: &str) -> PdResult<i128> {
    let stride = if side == "end" { -stride } else { stride };
    let oob = || {
        PdError::oob_datetime(format!(
            "Cannot generate range with {side}={endpoint} and periods={periods}"
        ))
    };
    // `np.int64(periods) * np.int64(stride)` and `np.int64(endpoint) + addend`, both
    // raising on overflow; a result on `NPY_NAT` counts as overflow.
    let addend = i128::from(periods) * stride;
    let fits = |v: i128| i64::try_from(v).is_ok();
    if fits(endpoint) && fits(stride) && fits(addend) {
        let result = endpoint + addend;
        if fits(result) && result != i128::from(i64::MIN) {
            return Ok(result);
        }
    }
    if !((stride > 0 && endpoint >= 0) || (stride < 0 && endpoint <= 0)) {
        return Err(PdError::new("AssertionError", ""));
    }
    if stride > 0 {
        let uresult = endpoint + addend;
        let i64max = i128::from(i64::MAX);
        if uresult <= i64max + stride {
            return Ok(uresult);
        }
    }
    Err(oob())
}

/// Python's `a // b` (towards negative infinity), `b` not zero.
fn floor_div(a: i128, b: i128) -> i128 {
    let q = a / b;
    if a % b != 0 && ((a < 0) != (b < 0)) {
        q - 1
    } else {
        q
    }
}

/// `np.linspace(0, end - start, periods, dtype="int64") + start`.
fn linspace_range(start: i64, end: i64, periods: i64) -> PdResult<Vec<i64>> {
    if periods < 0 {
        return Err(PdError::value(format!(
            "Number of samples, {periods}, must be non-negative."
        )));
    }
    let delta = i128::from(end) - i128::from(start);
    // `end - start` of two Python ints: NumPy takes a value beyond `int64` as `uint64`,
    // one below `int64` as an object array, which `subtract` cannot cast to float64.
    if delta < i128::from(i64::MIN) {
        return Err(PdError::new(
            "UFuncTypeError",
            "Cannot cast ufunc 'subtract' input 0 from dtype('O') to dtype('float64') with \
             casting rule 'same_kind'",
        ));
    }
    #[allow(clippy::cast_precision_loss)]
    let delta_f = delta as f64;
    let num =
        usize::try_from(periods).map_err(|_| PdError::not_implemented("periods beyond usize"))?;
    if i128::try_from(num).unwrap_or(i128::MAX) > MAX_RANGE_LEN {
        return Err(PdError::not_implemented(
            "a range of so many values: the allocation depends on the memory of the machine",
        ));
    }
    let div = periods - 1;
    let mut y: Vec<f64> = (0..num).map(|i| i as f64).collect();
    if div > 0 {
        #[allow(clippy::cast_precision_loss)]
        let div_f = div as f64;
        let step = delta_f / div_f;
        if step == 0.0 {
            for v in &mut y {
                *v = *v / div_f * delta_f;
            }
        } else {
            for v in &mut y {
                *v *= step;
            }
        }
    } else {
        for v in &mut y {
            *v *= delta_f;
        }
    }
    if num > 1 {
        y[num - 1] = delta_f;
    }
    Ok(y.iter()
        .map(|v| {
            let floored = v.floor();
            let int =
                if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&floored) {
                    eos_numeric::py::int(floored).unwrap_or(i64::MIN)
                } else {
                    i64::MIN
                };
            int.wrapping_add(start)
        })
        .collect())
}
