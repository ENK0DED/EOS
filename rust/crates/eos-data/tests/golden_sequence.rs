//! Replays the golden cases of `parity/targets/datasequence.py`: scripts of operations on
//! a `ParitySequence`.

mod common;

use common::{
    columns, configured, context, date_arg, decode, duration_arg, encode, encode_datetime,
    encode_series, error, first_difference, logged, ok, parity_record, parity_sequence, setup,
};
use eos_data::error::DataError;
use eos_data::sequence::{DataSequence, SeriesQuery};
use eos_data::series::{Column, Series};
use eos_data::timestamp::{DbTimestamp, instant_us};
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_pydantic::value::{Int, Value};
use eos_time::context::with_context;

fn pairs(value: &Value) -> Result<Vec<(String, Value)>, Error> {
    match value {
        Value::Dict(dict) => dict
            .iter()
            .map(|(k, v)| {
                Ok((
                    k.as_str_like().ok_or_else(|| setup("key"))?.to_owned(),
                    v.clone(),
                ))
            })
            .collect(),
        _ => Err(setup("not a dict")),
    }
}

fn arg(args: &[Value], i: usize) -> Value {
    args.get(i).cloned().unwrap_or(Value::None)
}

fn text(value: &Value) -> Result<String, Error> {
    value
        .as_str_like()
        .map(str::to_owned)
        .ok_or_else(|| setup("not a str"))
}

fn bool_of(value: &Value) -> bool {
    matches!(value, Value::Bool(true))
}

fn query(kwargs: &Value) -> Result<Result<SeriesQuery, DataError>, Error> {
    let mut q = SeriesQuery::default();
    for (key, value) in pairs(kwargs)? {
        match key.as_str() {
            "start_datetime" => q.start = date_arg(&value)?,
            "end_datetime" => q.end = date_arg(&value)?,
            "interval" => match duration_arg(&value) {
                Ok(d) => q.interval = d,
                Err(e) => return Ok(Err(e)),
            },
            "fill_method" => {
                q.fill_method = match value {
                    Value::None => None,
                    v => Some(text(&v)?),
                }
            }
            "resample_method" => q.resample_method = text(&value)?,
            "boundary" => q.boundary = text(&value)?,
            "dropna" => q.dropna = bool_of(&value),
            "align_to_interval" => q.align_to_interval = bool_of(&value),
            other => return Err(setup(format!("kwarg {other}"))),
        }
    }
    Ok(Ok(q))
}

fn record_or_none(record: Option<&eos_data::record::DataRecord>) -> Golden {
    record.map_or(Golden::Null, |r| encode(&r.0))
}

fn ts_text(ts: Option<DbTimestamp>) -> Golden {
    ts.map_or(Golden::Null, |t| Golden::Str(t.to_string()))
}

fn int(n: usize) -> Golden {
    Golden::Int(i64::try_from(n).unwrap_or(i64::MAX))
}

fn strings(items: &[String]) -> Golden {
    Golden::list(items.iter().map(|s| Golden::Str(s.clone())))
}

/// One operation; the outer error is a mistake of the test.
#[allow(clippy::too_many_lines)]
fn apply(
    sequence: &mut DataSequence,
    setup_value: &Golden,
    op: &[Golden],
) -> Result<Result<Golden, DataError>, Error> {
    let Some((name, rest)) = op.split_first() else {
        return Err(setup("empty op"));
    };
    let args: Vec<Value> = rest.iter().map(decode).collect::<Result<_, _>>()?;
    let date = |i: usize| date_arg(&arg(&args, i));
    let window = |i: usize| duration_arg(&arg(&args, i));
    Ok(match name.as_str()? {
        "insert" => {
            let class = sequence.record_class().clone();
            class
                .create(pairs(&arg(&args, 0))?)
                .and_then(|record| sequence.insert_by_datetime(record))
                .map(|()| Golden::Null)
        }
        "update" => {
            let at = date(0)?.ok_or_else(|| setup("date"))?;
            sequence
                .update_value(&at, pairs(&arg(&args, 1))?)
                .map(|()| Golden::Null)
        }
        "get" | "nearest" => {
            let at = date(0)?.ok_or_else(|| setup("date"))?;
            match window(1) {
                Err(e) => Err(e),
                Ok(w) => {
                    if name.as_str()? == "get" {
                        sequence
                            .get_by_datetime(&at, w.as_ref())
                            .map(record_or_none)
                    } else {
                        sequence
                            .get_nearest_by_datetime(&at, w.as_ref())
                            .map(record_or_none)
                    }
                }
            }
        }
        "dict" => {
            let (s, e) = (date(1)?, date(2)?);
            sequence
                .key_to_dict(
                    &text(&arg(&args, 0))?,
                    s.as_ref(),
                    e.as_ref(),
                    bool_of(&arg(&args, 3)),
                )
                .map(|items| {
                    Golden::map([(
                        "dict",
                        Golden::list(
                            items
                                .iter()
                                .map(|(k, v)| Golden::list([Golden::Str(k.clone()), encode(v)])),
                        ),
                    )])
                })
        }
        "lists" => {
            let (s, e) = (date(1)?, date(2)?);
            sequence
                .key_to_lists(
                    &text(&arg(&args, 0))?,
                    s.as_ref(),
                    e.as_ref(),
                    bool_of(&arg(&args, 3)),
                )
                .map(|(dates, values)| {
                    Golden::list([
                        Golden::list(dates.iter().map(encode_datetime)),
                        Golden::list(values.iter().map(encode)),
                    ])
                })
        }
        "raw" => {
            let (s, e) = (date(1)?, date(2)?);
            sequence
                .key_to_raw_series(
                    &text(&arg(&args, 0))?,
                    s.as_ref(),
                    e.as_ref(),
                    bool_of(&arg(&args, 3)),
                )
                .map(|series| encode_series(&series))
        }
        "value" => {
            let at = date(1)?.ok_or_else(|| setup("date"))?;
            match window(2) {
                Err(e) => Err(e),
                Ok(w) => sequence
                    .key_to_value(&text(&arg(&args, 0))?, &at, w.as_ref())
                    .map(|v| encode(&v)),
            }
        }
        "from_lists" => {
            let Value::List(dates) = arg(&args, 1) else {
                return Err(setup("dates"));
            };
            let dates = dates
                .iter()
                .map(|d| date_arg(d)?.ok_or_else(|| setup("date")))
                .collect::<Result<Vec<_>, _>>()?;
            let Value::List(values) = arg(&args, 2) else {
                return Err(setup("values"));
            };
            sequence
                .key_from_lists(&text(&arg(&args, 0))?, &dates, &values)
                .map(|()| Golden::Null)
        }
        "from_series" => {
            let Value::List(isos) = arg(&args, 1) else {
                return Err(setup("isos"));
            };
            let index = isos
                .iter()
                .map(|iso| {
                    let dt = common::datetime(&text(iso)?, "UTC")?;
                    instant_us(&dt).map_err(setup)
                })
                .collect::<Result<Vec<_>, _>>()?;
            let Value::List(values) = arg(&args, 2) else {
                return Err(setup("values"));
            };
            let series = Series::new(None, index, Column::infer(values));
            sequence
                .key_from_series(&text(&arg(&args, 0))?, &series)
                .map(|()| Golden::Null)
        }
        "series" | "array" => match query(&arg(&args, 1))? {
            Err(e) => Err(e),
            Ok(q) => {
                let key = text(&arg(&args, 0))?;
                if name.as_str()? == "series" {
                    sequence.key_to_series(&key, &q).map(|s| encode_series(&s))
                } else {
                    sequence
                        .key_to_array(&key, &q)
                        .map(|column| Golden::map(columns(&column)))
                }
            }
        },
        "delete" => {
            let (s, e) = (date(0)?, date(1)?);
            sequence.delete_by_datetime(s.as_ref(), e.as_ref()).map(int)
        }
        "key_delete" => {
            let (s, e) = (date(1)?, date(2)?);
            sequence
                .key_delete_by_datetime(&text(&arg(&args, 0))?, s.as_ref(), e.as_ref())
                .map(|()| Golden::Null)
        }
        "to_json" => sequence.to_json().map(Golden::Str),
        "from_json" | "from_dict" => {
            let mut other = DataSequence::new(parity_record(configured(setup_value)?), "Parity");
            let loaded = if name.as_str()? == "from_json" {
                other.load_json(&text(&arg(&args, 0))?)
            } else {
                other.load_dict(&arg(&args, 0))
            };
            loaded.and_then(|()| other.to_dict()).map(|d| encode(&d))
        }
        "min" => sequence
            .min_datetime()
            .map(|d| d.as_ref().map_or(Golden::Null, encode_datetime)),
        "max" => sequence
            .max_datetime()
            .map(|d| d.as_ref().map_or(Golden::Null, encode_datetime)),
        "range" => sequence
            .db_timestamp_range()
            .map(|(a, b)| Golden::list([ts_text(a), ts_text(b)])),
        "prev" | "next" => {
            let at = date(0)?.ok_or_else(|| setup("date"))?;
            let prev = name.as_str()? == "prev";
            DbTimestamp::from_datetime(&at).and_then(|ts| {
                if prev {
                    sequence.db_previous_timestamp(ts).map(ts_text)
                } else {
                    sequence.db_next_timestamp(ts).map(ts_text)
                }
            })
        }
        "len" => Ok(int(sequence.len())),
        "keys" => Ok(strings(&sequence.record_keys())),
        "writable" => Ok(strings(&sequence.record_keys_writable())),
        "count" => sequence.db_count_records().map(int),
        "stats" => sequence.db_get_stats().map(|v| encode(&v)),
        "compact" => {
            let age = duration_arg(&arg(&args, 0))
                .map_err(setup)?
                .ok_or_else(|| setup("age"))?;
            let interval = duration_arg(&arg(&args, 1))
                .map_err(setup)?
                .ok_or_else(|| setup("interval"))?;
            sequence
                .save()
                .and_then(|_| sequence.db_compact(Some(&[(age, interval)])))
                .map(int)
        }
        "vacuum" => {
            let hours = match arg(&args, 0) {
                Value::Int(Int::Small(h)) => Some(h),
                _ => None,
            };
            sequence.db_vacuum(hours, None).map(int)
        }
        "describe" => {
            let threshold = match arg(&args, 1) {
                Value::Float(f) => f,
                #[allow(clippy::cast_precision_loss)]
                Value::Int(Int::Small(i)) => i as f64,
                _ => return Err(setup("threshold")),
            };
            sequence
                .record_class()
                .key_from_description(&text(&arg(&args, 0))?, threshold)
                .map(|k| k.map_or(Golden::Null, Golden::Str))
        }
        other => return Err(setup(format!("op {other}"))),
    })
}

fn run(call: &Call) -> Result<Vec<Golden>, Error> {
    let setup_value = call.arg("setup")?;
    let mut sequence = parity_sequence(setup_value)?;
    if setup_value.as_map()?.get("compact_count").is_some() {
        sequence = sequence.with_store(Box::new(eos_data::store::MemoryStore::new()));
    }
    let mut outcomes = Vec::new();
    for op in call.arg("ops")?.as_list()? {
        let outcome = apply(&mut sequence, setup_value, op.as_list()?)?;
        outcomes.push(match outcome {
            Ok(value) => ok(value),
            Err(e) => error(&e),
        });
    }
    let state = sequence.to_dict().map_err(setup)?;
    outcomes.push(Golden::map([("state", encode(&state))]));
    Ok(outcomes)
}

fn replay(name: &str) -> Result<(), Error> {
    let case = Case::load(name)?;
    let mut report = Report::new();
    for call in &case.calls {
        let (outcomes, messages) = logged(|| with_context(context(call)?, || run(call)));
        let mut outcomes = outcomes?;
        outcomes.push(messages);
        if let Some(difference) = first_difference(call, &outcomes) {
            eprintln!("{difference}");
        }
        report.add(call.compare_result(Golden::list(outcomes)));
    }
    report.finish();
    Ok(())
}

#[test]
fn run_scripts() -> Result<(), Error> {
    replay("data/sequence/run_scripts")
}

#[test]
fn run_edits() -> Result<(), Error> {
    replay("data/sequence/run_edits")
}

#[test]
fn run_json() -> Result<(), Error> {
    replay("data/sequence/run_json")
}

#[test]
fn run_series() -> Result<(), Error> {
    replay("data/sequence/run_series")
}

#[test]
fn run_compact() -> Result<(), Error> {
    replay("data/sequence/run_compact")
}
