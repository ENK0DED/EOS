//! `prediction/elecpricecalibration.py`: the versioned, causal calibration of the raw q10
//! and q90 of the residual-load price model (U3).
//!
//! The archive is the JSON object the engine persists, as a [`Value`] tree: the functions
//! read it with Python's operations (`dict.get`, subscripts, `len`, iteration) and raise
//! what Python raises for each kind of value JSON can hold. The other arguments are typed
//! after the callers (`elecpriceresidualloadengine.py`) and the tests; `rust/PORTING.md`
//! lists what a typed caller can no longer pass.
//!
//! The order of the checks, of the conversions and of the float operations is the order of
//! the Python source, so that the same input raises the same first error and gives the
//! same bits.

use std::collections::BTreeMap;

use eos_numeric::py;
use eos_pydantic::value::{Dict, EnumKind, Int, Value, py_eq};
use eos_pydantic_time::value::to_input;
use eos_time::datetime::{Date, DateTime, Units};
use eos_time::datetimeutil::{Formatted, Input, to_aware_iso_datetime, to_datetime, to_iso_date};
use eos_time::timedelta::Num;
use eos_time::tz::TzArg;

use crate::error::{Error, Result};
use crate::pysort;

/// `MARKET_TIMEZONE`.
pub const MARKET_TIMEZONE: &str = "Europe/Berlin";
/// `LEVELS`.
pub const LEVELS: [&str; 5] = ["0.1", "0.25", "0.5", "0.75", "0.9"];
/// `CALIBRATED_HORIZONS`.
pub const CALIBRATED_HORIZONS: [i64; 2] = [4, 5];
/// `MIN_DAYS`.
pub const MIN_DAYS: usize = 40;
/// `WIDTH_FLOOR_CT`.
pub const WIDTH_FLOOR_CT: f64 = 2.0;
/// `SCHEMA_VERSION`.
pub const SCHEMA_VERSION: i64 = 1;

/// The nesting up to which this port lets eos-pydantic clone and drop the entries of an
/// archive, which it does by recursion: as `eos_server::secrets::KEY_NESTING`, far inside
/// what a 2 MiB stack survives unoptimized (between 3000 and 4500 levels).
pub const NESTING: usize = 500;

/// The error of `_number`.
const NON_FINITE: &str = "non-finite calibration value";

/// The samples of one issue day: `{4: [(y - q10, y - q90, scale), ...], 5: [...]}`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Horizons {
    /// The rows of lead day four.
    pub day4: Vec<(f64, f64, f64)>,
    /// The rows of lead day five.
    pub day5: Vec<(f64, f64, f64)>,
}

impl Horizons {
    fn rows(&self, n: i64) -> &[(f64, f64, f64)] {
        if n == 4 { &self.day4 } else { &self.day5 }
    }

    fn rows_mut(&mut self, n: i64) -> &mut Vec<(f64, f64, f64)> {
        if n == 4 {
            &mut self.day4
        } else {
            &mut self.day5
        }
    }
}

/// The records of `observed_entries`: issue days in the order of the archive, a repeated
/// day keeping its first place and its last value (a `dict` keyed by `Date`).
pub type Records = Vec<(Date, Horizons)>;

/// The corrections of `fit_parameters`: `{4: (lower, upper), 5: (lower, upper)}`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Parameters {
    /// The correction of lead day four.
    pub day4: (f64, f64),
    /// The correction of lead day five.
    pub day5: (f64, f64),
}

impl Parameters {
    fn of(&self, n: i64) -> (f64, f64) {
        if n == 4 { self.day4 } else { self.day5 }
    }
}

/// The calibrated quantiles: five rows of one value per hour.
pub type Quantiles = Vec<Vec<f64>>;

// ------------------------------------------------------------------ Python operations

/// `float(value)` of a `Real` that is not a `bool`; `None` for the other values.
///
/// An int mix-in enum member is an `int`, so a `Real`.
fn real(value: &Value) -> Result<Option<f64>> {
    match value {
        Value::Int(int) => int.to_f64().map(Some).ok_or_else(Error::int_too_large),
        Value::Float(float) => Ok(Some(*float)),
        Value::Enum(member)
            if matches!(member.class.kind, EnumKind::IntEnum | EnumKind::IntMixin) =>
        {
            real(member.value())
        }
        _ => Ok(None),
    }
}

/// `_number(value)` of a value of the archive or of the prices.
fn number(value: &Value) -> Result<f64> {
    match real(value)? {
        Some(float) if float.is_finite() => Ok(float),
        _ => Err(Error::value(NON_FINITE)),
    }
}

/// `_number(value)` of a float.
fn number_f64(value: f64) -> Result<f64> {
    if value.is_finite() {
        Ok(value)
    } else {
        Err(Error::value(NON_FINITE))
    }
}

/// `value.get(key)` of an object that must be a `dict`.
fn get<'a>(value: &'a Value, key: &str) -> Result<Option<&'a Value>> {
    match value {
        Value::Dict(dict) => Ok(dict.get(&Value::Str(key.to_owned()))),
        other => Err(Error::attribute(format!(
            "'{}' object has no attribute 'get'",
            other.type_name()
        ))),
    }
}

/// `TypeError` of a subscript of a value that has none.
fn not_subscriptable(value: &Value) -> Error {
    Error::type_error(format!(
        "'{}' object is not subscriptable",
        value.type_name()
    ))
}

/// `value[key]` with a `str` key.
fn item_str<'a>(value: &'a Value, key: &str) -> Result<&'a Value> {
    match value {
        Value::Dict(dict) => dict
            .get(&Value::Str(key.to_owned()))
            .ok_or_else(|| Error::key(Value::Str(key.to_owned()).repr())),
        Value::List(_) => Err(Error::type_error(
            "list indices must be integers or slices, not str",
        )),
        Value::Tuple(_) => Err(Error::type_error(
            "tuple indices must be integers or slices, not str",
        )),
        Value::Str(_) => Err(Error::type_error(
            "string indices must be integers, not 'str'",
        )),
        Value::Bytes(_) => Err(Error::type_error(
            "byte indices must be integers or slices, not str",
        )),
        other => Err(not_subscriptable(other)),
    }
}

/// An item of a container, owned where Python creates it (a character, a byte).
enum Item<'a> {
    Borrowed(&'a Value),
    Owned(Value),
}

impl Item<'_> {
    fn value(&self) -> &Value {
        match self {
            Item::Borrowed(value) => value,
            Item::Owned(value) => value,
        }
    }
}

/// `value[index]` with an `int` index below `len(value)`.
fn item_index(value: &Value, index: usize) -> Result<Item<'_>> {
    match value {
        Value::List(items) | Value::Tuple(items) => items
            .get(index)
            .map(Item::Borrowed)
            .ok_or_else(|| Error::value("index out of range")),
        Value::Str(text) => text
            .chars()
            .nth(index)
            .map(|c| Item::Owned(Value::Str(c.to_string())))
            .ok_or_else(|| Error::value("index out of range")),
        Value::Bytes(bytes) => bytes
            .get(index)
            .map(|b| Item::Owned(Value::from(i64::from(*b))))
            .ok_or_else(|| Error::value("index out of range")),
        Value::Dict(dict) => {
            let key = Value::Int(Int::Small(i64::try_from(index).unwrap_or(i64::MAX)));
            dict.get(&key)
                .map(Item::Borrowed)
                .ok_or_else(|| Error::key(key.repr()))
        }
        other => Err(not_subscriptable(other)),
    }
}

/// `len(value)`.
fn length(value: &Value) -> Result<usize> {
    match value {
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            Ok(items.len())
        }
        Value::Dict(dict) => Ok(dict.len()),
        Value::Str(text) => Ok(text.chars().count()),
        Value::Bytes(bytes) => Ok(bytes.len()),
        other => Err(Error::type_error(format!(
            "object of type '{}' has no len()",
            other.type_name()
        ))),
    }
}

/// `iter(value)`: the items a `for` loop sees.
fn iterate(value: &Value) -> Result<Vec<Item<'_>>> {
    match value {
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            Ok(items.iter().map(Item::Borrowed).collect())
        }
        Value::Dict(dict) => Ok(dict.iter().map(|(key, _)| Item::Borrowed(key)).collect()),
        Value::Str(text) => Ok(text
            .chars()
            .map(|c| Item::Owned(Value::Str(c.to_string())))
            .collect()),
        Value::Bytes(bytes) => Ok(bytes
            .iter()
            .map(|b| Item::Owned(Value::from(i64::from(*b))))
            .collect()),
        other => Err(Error::type_error(format!(
            "'{}' object is not iterable",
            other.type_name()
        ))),
    }
}

// ------------------------------------------------------------------ dates and times

/// `_day(value)`: `to_iso_date`.
fn day_of(value: &Input) -> Result<Date> {
    Ok(to_iso_date(value)?)
}

/// The `eos-time` input of a date, time, date-time, duration or zone object of the archive
/// (an extension value of `eos-pydantic-time`), read as a typed argument is.
fn time_object(value: &Value) -> Option<Input> {
    match value {
        Value::Ext(_) => to_input(value),
        _ => None,
    }
}

/// `_day(key)` of a key of the archive.
fn day_of_value(value: &Value) -> Result<Date> {
    if let Some(input) = time_object(value) {
        return day_of(&input);
    }
    match value {
        Value::Str(text) => day_of(&Input::Str(text.clone())),
        // `date.fromisoformat` of anything else; a str enum member is a str.
        other => match other.as_str_like() {
            Some(text) => day_of(&Input::Str(text.to_owned())),
            None => Err(Error::type_error("fromisoformat: argument must be str")),
        },
    }
}

/// `_time(value)`: `to_aware_iso_datetime(value, in_timezone="UTC")`.
///
/// A `date` or a `time` is not a `datetime`, so the reference calls its `replace("Z",
/// "+00:00")`, whose first argument must be an int. `eos_time` reports an
/// `AttributeError` there; this port raises the `TypeError` of Python (marked in
/// `rust/PORTING.md`).
fn time_of(value: &Input) -> Result<DateTime> {
    match value {
        Input::Date(_) | Input::Time(_) => Err(Error::type_error(
            "'str' object cannot be interpreted as an integer",
        )),
        other => Ok(to_aware_iso_datetime(other, "UTC")?),
    }
}

/// `_time(value)` of a value of the archive.
fn time_of_value(value: &Value) -> Result<DateTime> {
    if let Some(input) = time_object(value) {
        return time_of(&input);
    }
    match value {
        Value::Str(text) => time_of(&Input::Str(text.clone())),
        Value::Bytes(_) => Err(Error::type_error(
            "a bytes-like object is required, not 'str'",
        )),
        other => match other.as_str_like() {
            Some(text) => time_of(&Input::Str(text.to_owned())),
            None => Err(Error::attribute(format!(
                "'{}' object has no attribute 'replace'",
                other.type_name()
            ))),
        },
    }
}

fn utc() -> TzArg {
    TzArg::Name("UTC".to_owned())
}

/// `to_datetime(day.isoformat(), in_timezone=MARKET_TIMEZONE).in_timezone("UTC")`.
fn market_midnight_utc(day: &Date) -> Result<DateTime> {
    let start = match to_datetime(
        &Input::Str(day.isoformat()),
        &Input::None,
        &Input::Str(MARKET_TIMEZONE.to_owned()),
        false,
        false,
    )? {
        Formatted::Value(dt) => dt,
        Formatted::Text(text) => {
            return Err(Error::value(format!("unexpected text {text}")));
        }
    };
    Ok(start.in_timezone(&utc())?)
}

/// `_hours(day)`: the UTC hours of the market days D+2 to D+5.
///
/// # Errors
///
/// The errors of the date arithmetic near the ends of the calendar.
pub fn hours(day: &Date) -> Result<Vec<DateTime>> {
    let start = market_midnight_utc(&day.add(0, 0, Num::Int(0), Num::Int(2))?)?;
    let end = market_midnight_utc(&day.add(0, 0, Num::Int(0), Num::Int(6))?)?;
    let count = start.diff(&end, true)?.in_hours()?;
    (0..count)
        .map(|i| {
            Ok(start.add(&Units {
                hours: Num::Int(i),
                ..Units::default()
            })?)
        })
        .collect()
}

/// The check of `_validate_hours` on parsed hours.
fn check_hours(parsed: Vec<DateTime>, day: &Date) -> Result<Vec<DateTime>> {
    let expected = hours(day)?;
    let mut same = parsed.len() == expected.len();
    if same {
        for (a, b) in parsed.iter().zip(&expected) {
            if !a.eq(b)? {
                same = false;
                break;
            }
        }
    }
    if !same {
        return Err(Error::value(
            "calibration horizon is not the complete D+2..D+5 UTC series",
        ));
    }
    Ok(parsed)
}

/// `_validate_hours(hours, day)` of typed hours.
fn validate_hours(forecast_hours: &[Input], day: &Date) -> Result<Vec<DateTime>> {
    let parsed = forecast_hours
        .iter()
        .map(time_of)
        .collect::<Result<Vec<_>>>()?;
    check_hours(parsed, day)
}

/// `_validate_hours(entry["hours_utc"], day)` of a value of the archive.
fn validate_hours_value(value: &Value, day: &Date) -> Result<Vec<DateTime>> {
    let parsed = iterate(value)?
        .iter()
        .map(|item| time_of_value(item.value()))
        .collect::<Result<Vec<_>>>()?;
    check_hours(parsed, day)
}

/// `day.diff(t.in_timezone(MARKET_TIMEZONE).date(), abs=False).in_days()`.
fn lead_days(day: &Date, t: &DateTime) -> Result<i64> {
    let local = t.in_timezone(&TzArg::Name(MARKET_TIMEZONE.to_owned()))?;
    Ok(day.diff(&local.date(), false)?.in_days()?)
}

/// The key of an instant `_time` returned in the price lookup: those are all in UTC, and
/// aware date-times compare by instant, so the wall clock in UTC names the key.
type InstantKey = (i64, u32, u32, u32, u32, u32, u32);

fn instant_key(t: &DateTime) -> InstantKey {
    let n = &t.n;
    (
        n.year,
        n.month,
        n.day,
        n.hour,
        n.minute,
        n.second,
        n.microsecond,
    )
}

// ------------------------------------------------------------------ quantiles

/// `_quantile(values, probability, upper)`: the empirical quantile of rank
/// `ceil((n + 1) p)` (`upper`) or `floor((n + 1) p)`, clamped to the sample.
///
/// The sample is sorted as `sorted` of CPython 3.13 sorts it, so a NaN lands where it
/// does in Python.
///
/// # Errors
///
/// `ValueError("empty calibration sample")`.
pub fn quantile(values: &[f64], probability: f64, upper: bool) -> Result<f64> {
    let ordered = pysort::sorted(values, |a, b| a < b);
    if ordered.is_empty() {
        return Err(Error::value("empty calibration sample"));
    }
    #[allow(clippy::cast_precision_loss, reason = "float(int) of Python")]
    let scaled = (ordered.len() + 1) as f64 * probability;
    // `math.ceil` and `math.floor` of a float return an int of any size, or raise.
    if scaled.is_nan() {
        return Err(Error::value("cannot convert float NaN to integer"));
    }
    if scaled.is_infinite() {
        return Err(Error::overflow("cannot convert float infinity to integer"));
    }
    let rounded = if upper { scaled.ceil() } else { scaled.floor() };
    // `max(0, min(len - 1, rank - 1))`, clamped before the rank is narrowed: a whole
    // float minus 1 is exact below 2**53 and keeps its side of the bounds above.
    let last = ordered.len() - 1;
    let below = rounded - 1.0;
    #[allow(
        clippy::cast_precision_loss,
        reason = "a sample size, exact below 2**53"
    )]
    let index = if below >= last as f64 {
        last
    } else if below <= 0.0 {
        0
    } else {
        #[allow(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "a whole float between 0 and the last index"
        )]
        let index = below as usize;
        index
    };
    Ok(ordered[index])
}

// ------------------------------------------------------------------ the archive

/// `new_archive(basis_version)`: an empty archive for a residual-load model basis.
///
/// # Errors
///
/// `ValueError("basis version is required")` for an empty name.
pub fn new_archive(basis_version: &str) -> Result<Value> {
    if basis_version.is_empty() {
        return Err(Error::value("basis version is required"));
    }
    Ok(Value::Dict(Dict::from_str_pairs(vec![
        ("schema_version".to_owned(), Value::from(SCHEMA_VERSION)),
        ("basis_version".to_owned(), Value::from(basis_version)),
        ("entries".to_owned(), Value::Dict(Dict::new())),
    ])))
}

/// `_check_archive(archive, basis_version)`: the entries of a valid archive.
fn check_archive<'a>(archive: &'a Value, basis_version: &str) -> Result<&'a Dict> {
    let invalid = || Error::value("calibration archive schema or model basis differs");
    let Value::Dict(dict) = archive else {
        return Err(invalid());
    };
    let field = |name: &str| dict.get(&Value::Str(name.to_owned()));
    if !field("schema_version").is_some_and(|v| py_eq(v, &Value::from(SCHEMA_VERSION))) {
        return Err(invalid());
    }
    if !field("basis_version").is_some_and(|v| py_eq(v, &Value::from(basis_version))) {
        return Err(invalid());
    }
    match field("entries") {
        Some(Value::Dict(entries)) => Ok(entries),
        _ => Err(invalid()),
    }
}

/// `_validate_raw(raw_q, count)`: a copy of five ordered rows of `count` finite values.
fn validate_raw(raw_q: &[Vec<f64>], count: usize) -> Result<Quantiles> {
    if raw_q.len() != 5 || raw_q.iter().any(|row| row.len() != count) {
        return Err(Error::value("raw quantiles must have shape 5 x hours"));
    }
    let q = raw_q
        .iter()
        .map(|row| {
            row.iter()
                .map(|v| number_f64(*v))
                .collect::<Result<Vec<_>>>()
        })
        .collect::<Result<Vec<_>>>()?;
    if (0..count).any(|i| (0..4).any(|j| q[j][i] > q[j + 1][i])) {
        return Err(Error::value("raw quantiles are not ordered"));
    }
    Ok(q)
}

/// `archive_raw(archive, raw_q, forecast_hours, model_day, *, basis_version,
/// model_month, issued_at, origin)`: stores the first complete raw output of a day.
///
/// Returns `true` for a new entry and `false` when the day's first output is kept. Only
/// `archive` changes, and only by the new entry.
///
/// # Errors
///
/// As the reference: `ValueError` for an archive of another schema or basis, a bad day,
/// incomplete hours, raw quantiles of a wrong shape, not finite or not ordered, and an
/// unknown origin; the errors of parsing `issued_at`. `NotImplementedError` for entries
/// nested deeper than [`NESTING`] levels with keys of the archive after them (see
/// `insert_entry`), the archive unchanged.
#[allow(clippy::too_many_arguments, reason = "the signature of the reference")]
pub fn archive_raw(
    archive: &mut Value,
    raw_q: &[Vec<f64>],
    forecast_hours: &[Input],
    model_day: &Input,
    basis_version: &str,
    model_month: &str,
    issued_at: &Input,
    origin: &str,
) -> Result<bool> {
    let entries = check_archive(archive, basis_version)?;
    let day = day_of(model_day)?;
    let hours = validate_hours(forecast_hours, &day)?;
    let q = validate_raw(raw_q, hours.len())?;
    if origin != "live" && origin != "replay" {
        return Err(Error::value("unknown archive origin"));
    }
    let key = Value::Str(day.isoformat());
    if entries.get(&key).is_some() {
        return Ok(false);
    }
    let issued = time_of(issued_at)?.isoformat('T')?;
    let hours_utc = hours
        .iter()
        .map(|t| Ok(Value::Str(t.isoformat('T')?)))
        .collect::<Result<Vec<_>>>()?;
    let raw_quantiles = LEVELS
        .iter()
        .zip(q)
        .map(|(level, row)| {
            (
                (*level).to_owned(),
                Value::List(row.into_iter().map(Value::Float).collect()),
            )
        })
        .collect();
    let entry = Value::Dict(Dict::from_str_pairs(vec![
        ("model_day".to_owned(), Value::Str(day.isoformat())),
        ("model_month".to_owned(), Value::from(model_month)),
        ("issued_at".to_owned(), Value::Str(issued)),
        ("origin".to_owned(), Value::from(origin)),
        ("hours_utc".to_owned(), Value::List(hours_utc)),
        (
            "raw_quantiles".to_owned(),
            Value::Dict(Dict::from_str_pairs(raw_quantiles)),
        ),
    ]));
    insert_entry(archive, key, entry)?;
    Ok(true)
}

/// `archive["entries"][key] = entry`, every key of the archive in its place.
///
/// `Dict` has no mutable lookup. Entries that are the archive's last key are taken out,
/// given the entry and put back at the end, where they were. Otherwise a copy of them,
/// given the entry, replaces them in place. Both look for `"entries"` by comparing a
/// `str` with the keys, which recurses into no key; no other key moves.
///
/// # Errors
///
/// `NotImplementedError` for the copy of entries nested deeper than [`NESTING`]:
/// `Clone` and `Drop` of a `Value` recurse. The archive is left unchanged.
fn insert_entry(archive: &mut Value, key: Value, entry: Value) -> Result<()> {
    let Value::Dict(dict) = archive else {
        return Ok(());
    };
    let entries_key = Value::from("entries");
    let at = dict.iter().position(|(k, _)| py_eq(k, &entries_key));
    if at.is_some() && at == dict.len().checked_sub(1) {
        if let Some(Value::Dict(mut entries)) = dict.remove(&entries_key) {
            entries.insert(key, entry);
            dict.insert(entries_key, Value::Dict(entries));
        }
        return Ok(());
    }
    let Some(Value::Dict(entries)) = dict.get(&entries_key) else {
        return Ok(());
    };
    if nesting(entries) > NESTING {
        return Err(Error::not_ported(format!(
            "archive entries nested deeper than {NESTING} levels with keys after them are \
             not ported"
        )));
    }
    let mut copy = entries.clone();
    copy.insert(key, entry);
    dict.insert(entries_key, Value::Dict(copy));
    Ok(())
}

/// The nesting of containers in the values of a dict, counted without recursion (a
/// member of an enum holds its value, a model its fields, extra and private attributes).
fn nesting(dict: &Dict) -> usize {
    let mut deepest = 0;
    let mut todo: Vec<(&Value, usize)> = dict.iter().flat_map(|(k, v)| [(k, 1), (v, 1)]).collect();
    while let Some((value, depth)) = todo.pop() {
        deepest = deepest.max(depth);
        match value {
            Value::List(items)
            | Value::Tuple(items)
            | Value::Set(items)
            | Value::FrozenSet(items) => todo.extend(items.iter().map(|item| (item, depth + 1))),
            Value::Dict(inner) => {
                todo.extend(
                    inner
                        .iter()
                        .flat_map(|(k, v)| [(k, depth + 1), (v, depth + 1)]),
                );
            }
            Value::Model(model) => todo.extend(
                model
                    .dict
                    .iter()
                    .chain(model.extra.iter().flatten())
                    .chain(model.private.iter().flatten())
                    .map(|(_, v)| (v, depth + 1)),
            ),
            Value::Enum(member) => todo.push((member.value(), depth + 1)),
            _ => {}
        }
    }
    deepest
}

/// `observed_entries(archive, known_prices, *, basis_version, model_day, window_days)`:
/// the samples of the archived issues whose hours are all priced.
///
/// Issues that miss a price are left out whole. With `model_day` (neither `None` nor
/// `Some(Input::None)`), only the issues from `model_day - window_days` to
/// `model_day - 6` are read.
///
/// # Errors
///
/// As the reference: `ValueError` for an archive of another schema or basis, an entry whose
/// day differs from its key, incomplete hours or quantiles, quantiles not finite or not
/// ordered; `KeyError`, `TypeError` and `AttributeError` for entries of the wrong shape;
/// `OverflowError` for a price beyond the floats.
pub fn observed_entries(
    archive: &Value,
    known_prices: &[(Input, Value)],
    basis_version: &str,
    model_day: Option<&Input>,
    window_days: Option<Num>,
) -> Result<Records> {
    let entries = check_archive(archive, basis_version)?;
    let mut prices: BTreeMap<InstantKey, &Value> = BTreeMap::new();
    for (t, v) in known_prices {
        prices.insert(instant_key(&time_of(t)?), v);
    }
    let mut records: Records = Vec::new();
    for (key, entry) in entries.iter() {
        let day = day_of_value(key)?;
        // `if model_day is not None`: `Some(Input::None)` is `None` too (`apply` passes it).
        if let Some(model_day) = model_day.filter(|day| !matches!(day, Input::None)) {
            let current = day_of(model_day)?;
            if day > current.subtract(0, 0, Num::Int(0), Num::Int(6))? {
                continue;
            }
            if let Some(window) = window_days
                && day < current.subtract(0, 0, Num::Int(0), window)?
            {
                continue;
            }
        }
        if !get(entry, "model_day")?.is_some_and(|v| py_eq(v, key)) {
            return Err(Error::value("archive entry day differs from its key"));
        }
        let hours = validate_hours_value(item_str(entry, "hours_utc")?, &day)?;
        let mut observed = Vec::with_capacity(hours.len());
        let mut complete = true;
        for t in &hours {
            let price = match prices.get(&instant_key(t)) {
                Some(value) => real(value)?,
                None => None,
            };
            match price {
                Some(price) if price.is_finite() => observed.push(price),
                _ => {
                    complete = false;
                    break;
                }
            }
        }
        if !complete {
            continue;
        }
        let q = item_str(entry, "raw_quantiles")?;
        let keys = ["0.1", "0.25", "0.75", "0.9"];
        let mut columns = Vec::with_capacity(keys.len());
        for k in keys {
            let column = item_str(q, k)?;
            if length(column)? != hours.len() {
                return Err(Error::value("incomplete historical raw quantiles"));
            }
            columns.push(column);
        }
        let slot = match records.iter().position(|(d, _)| *d == day) {
            Some(slot) => {
                records[slot].1 = Horizons::default();
                slot
            }
            None => {
                records.push((day, Horizons::default()));
                records.len() - 1
            }
        };
        for (i, t) in hours.iter().enumerate() {
            let mut vals = [0.0; 4];
            for (val, column) in vals.iter_mut().zip(&columns) {
                *val = number(item_index(column, i)?.value())?;
            }
            // `vals != sorted(vals)` of finite floats.
            if vals.windows(2).any(|pair| pair[1] < pair[0]) {
                return Err(Error::value("historical quantiles are not ordered"));
            }
            let n = lead_days(&day, t)?;
            if CALIBRATED_HORIZONS.contains(&n) {
                let y = observed[i];
                let scale = py::max(vals[3] - vals[0], WIDTH_FLOOR_CT);
                records[slot]
                    .1
                    .rows_mut(n)
                    .push((y - vals[0], y - vals[3], scale));
            }
        }
    }
    Ok(records)
}

/// `window_days in (60, 120)`.
fn registered_window(window: Num) -> bool {
    match window {
        Num::Int(days) => days == 60 || days == 120,
        Num::Float(days) => days == 60.0 || days == 120.0,
    }
}

fn num_value(n: Num) -> Value {
    match n {
        Num::Int(i) => Value::from(i),
        Num::Float(f) => Value::Float(f),
    }
}

/// `fit_parameters(records, model_day, *, window_days, mode, outward_only)`: the
/// corrections of the complete issues from `model_day - window_days` to `model_day - 6`,
/// and the diagnostics.
///
/// Returns no parameters, with the status `insufficient_history`, below [`MIN_DAYS`]
/// issues. A day given twice in `records` counts once, with its last rows (as the keys of
/// a `dict`).
///
/// # Errors
///
/// `ValueError("unregistered calibration policy")` for a window other than 60 or 120 days
/// or a mode other than `additive` and `normalized`; the errors of the model day and of
/// `_quantile`; `ZeroDivisionError` for a scale of 0 in typed records.
pub fn fit_parameters(
    records: &[(Date, Horizons)],
    model_day: &Input,
    window_days: Num,
    mode: &str,
    outward_only: bool,
) -> Result<(Option<Parameters>, Value)> {
    if !registered_window(window_days) || (mode != "additive" && mode != "normalized") {
        return Err(Error::value("unregistered calibration policy"));
    }
    let day = day_of(model_day)?;
    let mut by_day: BTreeMap<Date, &Horizons> = BTreeMap::new();
    for (d, horizons) in records {
        by_day.insert(*d, horizons);
    }
    let mut eligible: Vec<(Date, &Horizons)> = Vec::new();
    for (d, horizons) in by_day {
        // The chained comparison evaluates its second bound only after the first holds.
        if day.subtract(0, 0, Num::Int(0), window_days)? <= d
            && d <= day.subtract(0, 0, Num::Int(0), Num::Int(6))?
        {
            eligible.push((d, horizons));
        }
    }
    let issue = |at: Option<&(Date, &Horizons)>| match at {
        Some((d, _)) => Value::Str(d.isoformat()),
        None => Value::None,
    };
    let ready = eligible.len() >= MIN_DAYS;
    let mut diagnostics = Dict::from_str_pairs(vec![
        ("method".to_owned(), Value::from(mode)),
        ("window_days".to_owned(), num_value(window_days)),
        ("outward_only".to_owned(), Value::Bool(outward_only)),
        (
            "sample_days".to_owned(),
            Value::from(i64::try_from(eligible.len()).unwrap_or(i64::MAX)),
        ),
        ("first_issue".to_owned(), issue(eligible.first())),
        ("last_issue".to_owned(), issue(eligible.last())),
        (
            "status".to_owned(),
            Value::from(if ready {
                "ready"
            } else {
                "insufficient_history"
            }),
        ),
    ]);
    if !ready {
        return Ok((None, Value::Dict(diagnostics)));
    }
    let normalized = mode == "normalized";
    let mut corrections = [(0.0, 0.0); 2];
    for (slot, n) in CALIBRATED_HORIZONS.into_iter().enumerate() {
        let rows: Vec<(f64, f64, f64)> = eligible
            .iter()
            .flat_map(|(_, horizons)| horizons.rows(n).iter().copied())
            .collect();
        let lower = rows
            .iter()
            .map(|&(a, _, s)| {
                if normalized {
                    py::true_div(a, s)
                } else {
                    Ok(a)
                }
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let upper = rows
            .iter()
            .map(|&(_, b, s)| {
                if normalized {
                    py::true_div(b, s)
                } else {
                    Ok(b)
                }
            })
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let low = quantile(&lower, 0.1, false)?;
        let high = quantile(&upper, 0.9, true)?;
        corrections[slot] = if outward_only {
            (py::min(low, 0.0), py::max(high, 0.0))
        } else {
            (low, high)
        };
    }
    let parameters = Parameters {
        day4: corrections[0],
        day5: corrections[1],
    };
    let correction = |(lower, upper): (f64, f64)| {
        Value::Dict(Dict::from_str_pairs(vec![
            ("lower".to_owned(), Value::Float(lower)),
            ("upper".to_owned(), Value::Float(upper)),
        ]))
    };
    diagnostics.insert(
        Value::from("corrections"),
        Value::Dict(Dict::from_str_pairs(vec![
            ("4".to_owned(), correction(parameters.day4)),
            ("5".to_owned(), correction(parameters.day5)),
        ])),
    );
    Ok((Some(parameters), Value::Dict(diagnostics)))
}

/// `apply_parameters(raw_q, forecast_hours, model_day, parameters, *, mode)`: a copy of
/// the quantiles with the corrections of lead days four and five.
///
/// # Errors
///
/// As `archive_raw` for the day, the hours and the quantiles; `ValueError` for a corrected
/// bound that is not finite.
pub fn apply_parameters(
    raw_q: &[Vec<f64>],
    forecast_hours: &[Input],
    model_day: &Input,
    parameters: Option<&Parameters>,
    mode: &str,
) -> Result<Quantiles> {
    let day = day_of(model_day)?;
    let hours = validate_hours(forecast_hours, &day)?;
    let mut result = validate_raw(raw_q, hours.len())?;
    let Some(parameters) = parameters else {
        return Ok(result);
    };
    for (i, t) in hours.iter().enumerate() {
        let n = lead_days(&day, t)?;
        if !CALIBRATED_HORIZONS.contains(&n) {
            continue;
        }
        let (lower, upper) = adjust_bounds(
            result[0][i],
            result[4][i],
            result[1][i],
            result[3][i],
            parameters.of(n),
            mode,
        )?;
        result[0][i] = lower;
        result[4][i] = upper;
    }
    Ok(result)
}

/// `adjust_bounds(lower, upper, inner_lower, inner_upper, parameters, *, mode)`: the
/// corrected outer bounds of one hour, never inside the inner quantiles.
///
/// # Errors
///
/// `ValueError("non-finite calibration value")` for a corrected bound that is not finite.
pub fn adjust_bounds(
    lower: f64,
    upper: f64,
    inner_lower: f64,
    inner_upper: f64,
    parameters: (f64, f64),
    mode: &str,
) -> Result<(f64, f64)> {
    let (lo, hi) = parameters;
    let scale = if mode == "normalized" {
        py::max(upper - lower, WIDTH_FLOOR_CT)
    } else {
        1.0
    };
    let low = py::min(inner_lower, number_f64(lower + lo * scale)?);
    let high = py::max(inner_upper, number_f64(upper + hi * scale)?);
    Ok((low, high))
}

/// `apply(raw_q, forecast_hours, model_day, archive, known_prices, *, basis_version,
/// window_days, mode, outward_only)`: the engine's adapter from raw quantiles to
/// calibrated quantiles and public diagnostics.
///
/// # Errors
///
/// The errors of [`observed_entries`], [`fit_parameters`] and [`apply_parameters`], in
/// that order.
#[allow(clippy::too_many_arguments, reason = "the signature of the reference")]
pub fn apply(
    raw_q: &[Vec<f64>],
    forecast_hours: &[Input],
    model_day: &Input,
    archive: &Value,
    known_prices: &[(Input, Value)],
    basis_version: &str,
    window_days: Num,
    mode: &str,
    outward_only: bool,
) -> Result<(Quantiles, Value)> {
    let records = observed_entries(
        archive,
        known_prices,
        basis_version,
        Some(model_day),
        Some(window_days),
    )?;
    let (parameters, diagnostics) =
        fit_parameters(&records, model_day, window_days, mode, outward_only)?;
    let result = apply_parameters(raw_q, forecast_hours, model_day, parameters.as_ref(), mode)?;
    Ok((result, diagnostics))
}
