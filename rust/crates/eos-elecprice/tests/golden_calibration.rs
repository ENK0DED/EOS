//! Replays the golden cases of `parity/targets/elecpricecalibration.py`.
//!
//! The compact forms of the archive, the hours, the prices, the raw quantiles and the
//! records are described in the module docstring of the target; the functions here expand
//! them as the target does.

mod common;

use common::{Registry, decode, encode};
use eos_elecprice::calibration::{self, Horizons, LEVELS, Parameters, Quantiles};
use eos_elecprice::pysort;
use eos_parity::{Array, Case, Error, Map, Report, Value as Golden};
use eos_pydantic::value::{Dict, Int, Value, py_eq};
use eos_pydantic_time::objects::{DateObject, DateTimeObject, TimeObject};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::datetime::{Date, DateTime, DtClass, Naive};
use eos_time::datetimeutil::{Input, to_iso_date};
use eos_time::timedelta::{Num, TimeDelta};
use eos_time::tz::{self, TzArg};
use eos_time::tzdb::TzSource;

const HOUR_US: i64 = 3_600_000_000;
const OFFSETS: [f64; 5] = [-1.0, -0.5, 0.0, 0.5, 1.0];
const QUANTILES_MARK: &str = "<raw quantiles in the result's quantiles>";

fn setup(what: impl std::fmt::Display) -> Error {
    Error::Value(format!("setup: {what}"))
}

/// The recorder's process: `TZ=UTC`, the bundled zones.
fn utc_process() -> Context {
    Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(0))
}

fn value(golden: &Golden) -> Value {
    decode(golden, &Registry::default())
}

/// `EPOCH + timedelta(microseconds=us)` in `datetime.timezone.utc`.
fn utc_datetime(us: i64) -> Result<DateTime, Error> {
    let naive = Naive::date(1970, 1, 1)
        .add(&TimeDelta::from_microseconds(i128::from(us)).map_err(|e| setup(e.message))?)
        .map_err(|e| setup(e.message))?;
    Ok(DateTime::new(
        naive,
        0,
        Some(tz::std_utc()),
        DtClass::Stdlib,
    ))
}

/// The argument a Python value stands for in the typed signatures.
fn input_of(value: &Value) -> Result<Input, Error> {
    Ok(match value {
        Value::None => Input::None,
        Value::Bool(b) => Input::Bool(*b),
        Value::Int(Int::Small(i)) => Input::Int(*i),
        Value::Int(Int::Big(big)) => {
            let digits = big.to_string();
            let negative = digits.starts_with('-');
            Input::BigInt(eos_time::pyint::BigInt::from_ascii_digits(
                digits.trim_start_matches('-').as_bytes(),
                negative,
            ))
        }
        Value::Float(f) => Input::Float(*f),
        Value::Str(s) => Input::Str(s.clone()),
        Value::List(items) => Input::List(items.iter().map(input_of).collect::<Result<_, _>>()?),
        Value::Tuple(items) => Input::Tuple(items.iter().map(input_of).collect::<Result<_, _>>()?),
        Value::Ext(ext) => {
            let any = ext.0.as_any();
            if let Some(object) = any.downcast_ref::<DateTimeObject>() {
                Input::DateTime(object.0.clone())
            } else if let Some(object) = any.downcast_ref::<DateObject>() {
                Input::Date(object.0)
            } else if let Some(object) = any.downcast_ref::<TimeObject>() {
                Input::Time(object.0.clone())
            } else {
                return Err(setup("an extension value"));
            }
        }
        other => return Err(setup(format!("no input for {other:?}"))),
    })
}

fn input(golden: &Golden) -> Result<Input, Error> {
    input_of(&value(golden))
}

fn text(golden: &Golden) -> Result<&str, Error> {
    golden.as_str()
}

fn num(golden: &Golden) -> Result<Option<Num>, Error> {
    Ok(match golden {
        Golden::Null => None,
        Golden::Bool(b) => Some(Num::Int(i64::from(*b))),
        Golden::Int(i) => Some(Num::Int(*i)),
        Golden::Float(f) => Some(Num::Float(*f)),
        other => return Err(setup(format!("a number of days: {other:?}"))),
    })
}

fn field<'a>(map: &'a Map, key: &str) -> Result<&'a Golden, Error> {
    map.get(key).ok_or_else(|| setup(format!("no {key}")))
}

fn index(golden: &Golden) -> Result<usize, Error> {
    usize::try_from(golden.as_i64()?).map_err(setup)
}

// --------------------------------------------------------------------------------------
// The compact forms
// --------------------------------------------------------------------------------------

fn dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    ))
}

/// `container[part]` as an edit names it: a dict key or a list index (negative from the
/// end).
enum Part {
    Key(Value),
    Index(i64),
}

fn part_of(golden: &Golden) -> Result<Part, Error> {
    match golden {
        Golden::Str(s) => Ok(Part::Key(Value::Str(s.clone()))),
        Golden::Int(i) => Ok(Part::Index(*i)),
        other => Err(setup(format!("a path part: {other:?}"))),
    }
}

fn list_position(len: usize, i: i64) -> Result<usize, Error> {
    let len = i64::try_from(len).map_err(setup)?;
    let at = if i < 0 { len + i } else { i };
    if (0..len).contains(&at) {
        usize::try_from(at).map_err(setup)
    } else {
        Err(setup("index out of range"))
    }
}

/// `_edit`: `target[path] = new` (`None`: `del target[path]`), rebuilding the dicts in
/// their order.
fn edited(target: Value, path: &[Part], new: Option<&Value>) -> Result<Value, Error> {
    let Some((head, rest)) = path.split_first() else {
        return Err(setup("an empty path"));
    };
    match (target, head) {
        (Value::Dict(d), Part::Key(key)) => {
            let mut out = Dict::new();
            let mut found = false;
            for (k, v) in d.into_pairs() {
                if py_eq(&k, key) {
                    found = true;
                    if rest.is_empty() {
                        if let Some(new) = new {
                            out.insert(k, new.clone());
                        }
                    } else {
                        out.insert(k, edited(v, rest, new)?);
                    }
                } else {
                    out.insert(k, v);
                }
            }
            if !found {
                match (rest.is_empty(), new) {
                    (true, Some(new)) => out.insert(key.clone(), new.clone()),
                    _ => return Err(setup("a missing key")),
                }
            }
            Ok(Value::Dict(out))
        }
        (Value::List(mut items), Part::Index(i)) => {
            let at = list_position(items.len(), *i)?;
            if rest.is_empty() {
                match new {
                    Some(new) => items[at] = new.clone(),
                    None => {
                        items.remove(at);
                    }
                }
            } else {
                let child = std::mem::replace(&mut items[at], Value::None);
                items[at] = edited(child, rest, new)?;
            }
            Ok(Value::List(items))
        }
        _ => Err(setup("an edit of another kind of value")),
    }
}

/// `_archive`: the archive of a spec, or the decoded value.
fn archive_of(golden: &Golden) -> Result<Value, Error> {
    let Golden::Map(spec) = golden else {
        return Ok(value(golden));
    };
    if !spec.contains_key("days") {
        return Ok(value(golden));
    }
    let schema = spec.get("schema").map_or(Value::from(1), value);
    let days = field(spec, "days")?.as_list()?;
    let starts = field(spec, "start_us")?.to_i64s()?;
    let counts = field(spec, "count")?.to_i64s()?;
    let bases = field(spec, "base")?.to_f64s()?;
    let widths = field(spec, "width")?.to_f64s()?;
    let pattern = field(spec, "pattern")?.to_f64s()?;
    let mut entries = Dict::new();
    for (d, day) in days.iter().enumerate() {
        let day = text(day)?;
        let count = usize::try_from(counts[d]).map_err(setup)?;
        let mut hours = Vec::with_capacity(count);
        for i in 0..count {
            let i = i64::try_from(i).map_err(setup)?;
            let t = utc_datetime(starts[d] + i * HOUR_US)?;
            hours.push(Value::Str(t.isoformat('T').map_err(|e| setup(e.message))?));
        }
        let quantiles = LEVELS
            .iter()
            .zip(OFFSETS)
            .map(|(level, offset)| {
                let row = (0..count)
                    .map(|i| Value::Float(bases[d] + pattern[i] + offset * widths[d]))
                    .collect();
                ((*level).to_owned(), Value::List(row))
            })
            .collect();
        entries.insert(
            Value::from(day),
            dict(vec![
                ("model_day", Value::from(day)),
                (
                    "model_month",
                    Value::from(day.chars().take(7).collect::<String>()),
                ),
                ("issued_at", Value::from(format!("{day}T06:00:00+00:00"))),
                ("origin", Value::from("live")),
                ("hours_utc", Value::List(hours)),
                (
                    "raw_quantiles",
                    Value::Dict(Dict::from_str_pairs(quantiles)),
                ),
            ]),
        );
    }
    let mut archive = dict(vec![
        ("schema_version", schema),
        ("basis_version", Value::from(text(field(spec, "basis")?)?)),
        ("entries", Value::Dict(entries)),
    ]);
    if let Some(edits) = spec.get("edits") {
        for edit in edits.as_list()? {
            let parts = edit.as_list()?;
            let path = parts[0]
                .as_list()?
                .iter()
                .map(part_of)
                .collect::<Result<Vec<_>, _>>()?;
            let new = match text(&parts[1])? {
                "set" => Some(value(&parts[2])),
                _ => None,
            };
            archive = edited(archive, &path, new.as_ref())?;
        }
    }
    Ok(archive)
}

/// `_instants`: the instants of a spec, or the decoded list.
fn instants(golden: &Golden) -> Result<Vec<Input>, Error> {
    if let Golden::Map(spec) = golden
        && spec.contains_key("start_us")
    {
        let start = field(spec, "start_us")?.as_i64()?;
        let count = field(spec, "count")?.as_i64()?;
        let berlin = text(field(spec, "form")?)? == "berlin";
        return (0..count)
            .map(|i| {
                let t = utc_datetime(start + i * HOUR_US)?;
                if berlin {
                    let local = t
                        .in_timezone(&TzArg::Name("Europe/Berlin".to_owned()))
                        .map_err(|e| setup(e.message))?;
                    Ok(Input::Str(
                        local.isoformat('T').map_err(|e| setup(e.message))?,
                    ))
                } else {
                    Ok(Input::DateTime(t))
                }
            })
            .collect();
    }
    match value(golden) {
        Value::List(items) => items.iter().map(input_of).collect(),
        other => Err(setup(format!("hours: {other:?}"))),
    }
}

/// `_prices`: the items of the dict of known prices.
fn prices(golden: &Golden) -> Result<Vec<(Input, Value)>, Error> {
    if let Golden::Map(spec) = golden
        && spec.contains_key("values")
    {
        let mut values: Vec<Value> = field(spec, "values")?
            .to_f64s()?
            .into_iter()
            .map(Value::Float)
            .collect();
        if let Some(sets) = spec.get("set") {
            for set in sets.as_list()? {
                let pair = set.as_list()?;
                values[index(&pair[0])?] = value(&pair[1]);
            }
        }
        let dropped = match spec.get("drop") {
            Some(drop) => drop
                .as_list()?
                .iter()
                .map(index)
                .collect::<Result<Vec<_>, _>>()?,
            None => Vec::new(),
        };
        let mut items: Vec<(Input, Value)> = instants(golden)?
            .into_iter()
            .zip(values)
            .enumerate()
            .filter(|(i, _)| !dropped.contains(i))
            .map(|(_, item)| item)
            .collect();
        if let Some(extra) = spec.get("extra") {
            for pair in extra.as_list()? {
                let pair = pair.as_list()?;
                items.push((input(&pair[0])?, value(&pair[1])));
            }
        }
        return Ok(items);
    }
    match value(golden) {
        Value::Dict(d) => d
            .iter()
            .map(|(k, v)| Ok((input_of(k)?, v.clone())))
            .collect(),
        other => Err(setup(format!("prices: {other:?}"))),
    }
}

/// `_raw`: rows of floats.
fn raw(golden: &Golden) -> Result<Vec<Vec<f64>>, Error> {
    if let Golden::Array(array) = golden {
        let shape = array.shape();
        let flat = array.to_f64()?;
        let width = shape.get(1).copied().unwrap_or(0);
        return Ok(flat.chunks(width.max(1)).map(<[f64]>::to_vec).collect());
    }
    golden.as_list()?.iter().map(Golden::to_f64s).collect()
}

fn records_of(golden: &Golden) -> Result<Vec<(Date, Horizons)>, Error> {
    let spec = golden.as_map()?;
    let days = field(spec, "days")?.as_list()?;
    let rows = |n: &str, rows: &str| -> Result<(Vec<i64>, Vec<f64>), Error> {
        Ok((field(spec, n)?.to_i64s()?, field(spec, rows)?.to_f64s()?))
    };
    let (n4, rows4) = rows("n4", "rows4")?;
    let (n5, rows5) = rows("n5", "rows5")?;
    let take = |flat: &[f64], at: &mut usize, n: i64| -> Result<Vec<(f64, f64, f64)>, Error> {
        let n = usize::try_from(n).map_err(setup)?;
        let out = (0..n)
            .map(|r| {
                let i = 3 * (*at + r);
                (flat[i], flat[i + 1], flat[i + 2])
            })
            .collect();
        *at += n;
        Ok(out)
    };
    let (mut at4, mut at5) = (0, 0);
    let mut records: Vec<(Date, Horizons)> = Vec::new();
    for (d, day) in days.iter().enumerate() {
        let day = Input::Str(text(day)?.to_owned());
        let date =
            with_context(utc_process(), || to_iso_date(&day)).map_err(|e| setup(e.message))?;
        let horizons = Horizons {
            day4: take(&rows4, &mut at4, n4[d])?,
            day5: take(&rows5, &mut at5, n5[d])?,
        };
        match records.iter_mut().find(|(other, _)| *other == date) {
            Some(slot) => slot.1 = horizons,
            None => records.push((date, horizons)),
        }
    }
    Ok(records)
}

fn records_out(records: &[(Date, Horizons)]) -> Golden {
    let mut map = Map::new();
    map.insert(
        "days",
        Golden::List(
            records
                .iter()
                .map(|(d, _)| Golden::Str(d.isoformat()))
                .collect(),
        ),
    );
    for n in [4, 5] {
        let pick = |h: &Horizons| {
            if n == 4 {
                h.day4.clone()
            } else {
                h.day5.clone()
            }
        };
        let counts: Vec<i64> = records
            .iter()
            .map(|(_, h)| i64::try_from(pick(h).len()).unwrap_or(i64::MAX))
            .collect();
        let flat: Vec<f64> = records
            .iter()
            .flat_map(|(_, h)| pick(h))
            .flat_map(|(a, b, s)| [a, b, s])
            .collect();
        map.insert(format!("n{n}"), Golden::from(counts));
        map.insert(
            format!("rows{n}"),
            Golden::Array(Array::from_f64(&[flat.len() / 3, 3], &flat)),
        );
    }
    Golden::Map(map)
}

fn parameters_of(golden: &Golden) -> Result<Option<Parameters>, Error> {
    if golden.is_null() {
        return Ok(None);
    }
    let pair = |g: &Golden| -> Result<(f64, f64), Error> {
        let items = g.as_list()?;
        Ok((items[0].as_f64()?, items[1].as_f64()?))
    };
    let items = golden.as_list()?;
    Ok(Some(Parameters {
        day4: pair(&items[0])?,
        day5: pair(&items[1])?,
    }))
}

fn parameters_out(parameters: Option<&Parameters>) -> Golden {
    let pair = |(a, b): (f64, f64)| Golden::List(vec![Golden::Float(a), Golden::Float(b)]);
    parameters.map_or(Golden::Null, |p| {
        Golden::List(vec![pair(p.day4), pair(p.day5)])
    })
}

fn quantiles_out(result: &Quantiles) -> Golden {
    let width = result.first().map_or(0, Vec::len);
    let flat: Vec<f64> = result.iter().flatten().copied().collect();
    Golden::Array(Array::from_f64(&[result.len(), width], &flat))
}

/// `{"added": added, **_archive_out(archive)}`: the archive with its regular raw
/// quantiles as arrays.
fn archive_out(added: bool, archive: &Value) -> Golden {
    let (archive, quantiles) = compact(archive);
    Golden::map([
        ("added", Golden::Bool(added)),
        ("archive", archive),
        ("quantiles", quantiles),
    ])
}

/// The result of `archive_raw_kept` of the target: the exception and the archive after it.
fn kept_out(outcome: &Result<bool, eos_elecprice::Error>, archive: &Value) -> Golden {
    let raised = match outcome {
        Ok(_) => Golden::Null,
        Err(error) => Golden::map([
            ("type", Golden::Str(error.class.to_owned())),
            ("message", Golden::Str(error.message.clone())),
        ]),
    };
    let (archive, quantiles) = compact(archive);
    Golden::map([
        ("raised", raised),
        ("archive", archive),
        ("quantiles", quantiles),
    ])
}

/// The archive encoded, with the raw quantiles of its entries apart (`_archive_out`).
fn compact(archive: &Value) -> (Golden, Golden) {
    let mut quantiles = Map::new();
    let copy = match archive {
        Value::Dict(top) => {
            let mut out = Dict::new();
            for (key, item) in top.iter() {
                let item = match item {
                    Value::Dict(entries) if py_eq(key, &Value::from("entries")) => {
                        let mut kept = Dict::new();
                        for (k, entry) in entries.iter() {
                            kept.insert(k.clone(), compact_entry(k, entry, &mut quantiles));
                        }
                        Value::Dict(kept)
                    }
                    other => other.clone(),
                };
                out.insert(key.clone(), item);
            }
            Value::Dict(out)
        }
        other => other.clone(),
    };
    (encode(&copy), Golden::Map(quantiles))
}

fn compact_entry(key: &Value, entry: &Value, quantiles: &mut Map) -> Value {
    let (Value::Str(name), Value::Dict(fields)) = (key, entry) else {
        return entry.clone();
    };
    let Some(Value::Dict(q)) = fields.get(&Value::from("raw_quantiles")) else {
        return entry.clone();
    };
    let names: Vec<&Value> = q.iter().map(|(k, _)| k).collect();
    let levels_in_order = names.len() == LEVELS.len()
        && names
            .iter()
            .zip(LEVELS)
            .all(|(k, level)| py_eq(k, &Value::from(level)));
    let mut rows: Vec<Vec<f64>> = Vec::new();
    for (_, row) in q.iter() {
        let Value::List(items) = row else {
            return entry.clone();
        };
        let mut floats = Vec::with_capacity(items.len());
        for item in items {
            let Value::Float(f) = item else {
                return entry.clone();
            };
            floats.push(*f);
        }
        rows.push(floats);
    }
    let width = rows.first().map_or(0, Vec::len);
    if !levels_in_order || rows.iter().any(|r| r.len() != width) {
        return entry.clone();
    }
    let flat: Vec<f64> = rows.concat();
    quantiles.insert(
        name.clone(),
        Golden::Array(Array::from_f64(&[5, width], &flat)),
    );
    let mut out = Dict::new();
    for (k, v) in fields.iter() {
        let v = if py_eq(k, &Value::from("raw_quantiles")) {
            Value::from(QUANTILES_MARK)
        } else {
            v.clone()
        };
        out.insert(k.clone(), v);
    }
    Value::Dict(out)
}

// --------------------------------------------------------------------------------------
// The tests
// --------------------------------------------------------------------------------------

#[test]
fn sort() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("elecprice/calibration/sort")?.calls {
        let values = call.arg("values")?.to_f64s()?;
        report.add(call.compare_result(Golden::from(pysort::sorted(&values, |a, b| a < b))));
    }
    report.finish();
    Ok(())
}

#[test]
fn quantile() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("elecprice/calibration/quantile")?.calls {
        let values = call.arg("values")?.to_f64s()?;
        let probability = call.arg("probability")?.as_f64()?;
        let upper = call.arg("upper")?.as_bool()?;
        report.add(call.compare_outcome(
            calibration::quantile(&values, probability, upper).map(Golden::Float),
        ));
    }
    report.finish();
    Ok(())
}

#[test]
fn new_archive() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("elecprice/calibration/new_archive")?.calls {
        let basis = text(call.arg("basis_version")?)?;
        report.add(call.compare_outcome(calibration::new_archive(basis).map(|v| encode(&v))));
    }
    report.finish();
    Ok(())
}

#[test]
fn archive_raw() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("elecprice/calibration/archive_raw")?.calls {
        let outcome = with_context(utc_process(), || -> Result<_, Error> {
            let mut archive = archive_of(call.arg("archive")?)?;
            let raw_q = raw(call.arg("raw_q")?)?;
            let hours = instants(call.arg("forecast_hours")?)?;
            let model_day = input(call.arg("model_day")?)?;
            let issued_at = input(call.arg("issued_at")?)?;
            Ok(calibration::archive_raw(
                &mut archive,
                &raw_q,
                &hours,
                &model_day,
                text(call.arg("basis_version")?)?,
                text(call.arg("model_month")?)?,
                &issued_at,
                text(call.arg("origin")?)?,
            )
            .map(|added| archive_out(added, &archive)))
        })?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn archive_raw_kept() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("elecprice/calibration/archive_raw_kept")?.calls {
        let outcome = with_context(utc_process(), || -> Result<_, Error> {
            let mut archive = archive_of(call.arg("archive")?)?;
            let raw_q = raw(call.arg("raw_q")?)?;
            let hours = instants(call.arg("forecast_hours")?)?;
            let model_day = input(call.arg("model_day")?)?;
            let issued_at = input(call.arg("issued_at")?)?;
            let outcome = calibration::archive_raw(
                &mut archive,
                &raw_q,
                &hours,
                &model_day,
                text(call.arg("basis_version")?)?,
                text(call.arg("model_month")?)?,
                &issued_at,
                text(call.arg("origin")?)?,
            );
            Ok(kept_out(&outcome, &archive))
        })?;
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn observed_entries() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("elecprice/calibration/observed_entries")?.calls {
        let outcome = with_context(utc_process(), || -> Result<_, Error> {
            let archive = archive_of(call.arg("archive")?)?;
            let known = prices(call.arg("known_prices")?)?;
            let model_day = match value(call.arg("model_day")?) {
                Value::None => None,
                other => Some(input_of(&other)?),
            };
            Ok(calibration::observed_entries(
                &archive,
                &known,
                text(call.arg("basis_version")?)?,
                model_day.as_ref(),
                num(call.arg("window_days")?)?,
            )
            .map(|records| records_out(&records)))
        })?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn fit_parameters() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("elecprice/calibration/fit_parameters")?.calls {
        let outcome = with_context(utc_process(), || -> Result<_, Error> {
            let records = records_of(call.arg("records")?)?;
            let window = num(call.arg("window_days")?)?.ok_or_else(|| setup("window"))?;
            Ok(calibration::fit_parameters(
                &records,
                &input(call.arg("model_day")?)?,
                window,
                text(call.arg("mode")?)?,
                call.arg("outward_only")?.as_bool()?,
            )
            .map(|(parameters, diagnostics)| {
                Golden::map([
                    ("parameters", parameters_out(parameters.as_ref())),
                    ("diagnostics", encode(&diagnostics)),
                ])
            }))
        })?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn apply_parameters() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("elecprice/calibration/apply_parameters")?.calls {
        let outcome = with_context(utc_process(), || -> Result<_, Error> {
            let parameters = parameters_of(call.arg("parameters")?)?;
            Ok(calibration::apply_parameters(
                &raw(call.arg("raw_q")?)?,
                &instants(call.arg("forecast_hours")?)?,
                &input(call.arg("model_day")?)?,
                parameters.as_ref(),
                text(call.arg("mode")?)?,
            )
            .map(|result| quantiles_out(&result)))
        })?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn adjust_bounds() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("elecprice/calibration/adjust_bounds")?.calls {
        let f = |name: &str| call.arg(name).and_then(Golden::as_f64);
        let parameters = call.arg("parameters")?.as_list()?;
        let actual = calibration::adjust_bounds(
            f("lower")?,
            f("upper")?,
            f("inner_lower")?,
            f("inner_upper")?,
            (parameters[0].as_f64()?, parameters[1].as_f64()?),
            text(call.arg("mode")?)?,
        )
        .map(|(lo, hi)| Golden::List(vec![Golden::Float(lo), Golden::Float(hi)]));
        report.add(call.compare_outcome(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn apply() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("elecprice/calibration/apply")?.calls {
        let outcome = with_context(utc_process(), || -> Result<_, Error> {
            let window = num(call.arg("window_days")?)?.ok_or_else(|| setup("window"))?;
            Ok(calibration::apply(
                &raw(call.arg("raw_q")?)?,
                &instants(call.arg("forecast_hours")?)?,
                &input(call.arg("model_day")?)?,
                &archive_of(call.arg("archive")?)?,
                &prices(call.arg("known_prices")?)?,
                text(call.arg("basis_version")?)?,
                window,
                text(call.arg("mode")?)?,
                call.arg("outward_only")?.as_bool()?,
            )
            .map(|(result, diagnostics)| {
                Golden::map([
                    ("quantiles", quantiles_out(&result)),
                    ("diagnostics", encode(&diagnostics)),
                ])
            }))
        })?;
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}
