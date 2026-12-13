//! Replays the golden cases of `parity/targets/databasecore.py`: `pickle.dumps` and
//! `pickle.loads`, `DatabaseTimestamp` with the sentinels, and the compression helpers
//! of `DatabaseBackendABC`.

mod common;
mod dates;

use std::rc::Rc;

use eos_database::compression::{deserialize_data, serialize_data};
use eos_database::pickle::{self, PickleError, PyStr, Value};
use eos_database::timestamp::{self, Timestamp};
use eos_numeric::PyException;
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_time::datetimeutil::Input;

fn bytes_outcome(result: Result<Vec<u8>, PickleError>) -> Result<Golden, PickleError> {
    result.map(Golden::Bytes)
}

fn protocol(call: &Call) -> Result<u8, Error> {
    u8::try_from(call.arg("protocol")?.as_i64()?).map_err(|_| common::err("protocol"))
}

fn error_node(class: &str, message: &str) -> Golden {
    Golden::map([(
        "error",
        Golden::List(vec![
            Golden::Str(class.to_owned()),
            Golden::Str(message.to_owned()),
        ]),
    )])
}

#[test]
fn dumps_of_labelled_values() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("database/core/pickle/dumps")?.calls {
        let value = common::decode(call.arg("value")?)?;
        report.add(call.compare_outcome(bytes_outcome(pickle::dumps(&value, protocol(call)?))));
    }
    report.finish();
    Ok(())
}

#[test]
fn dumps_of_random_values() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("database/core/pickle/dumps_each")?.calls {
        let mut out = Vec::new();
        for desc in call.arg("values")?.as_list()? {
            let value = common::decode(desc)?;
            out.push(Golden::Bytes(
                pickle::dumps(&value, protocol(call)?).map_err(|e| common::err(e.to_string()))?,
            ));
        }
        report.add(call.compare_result(Golden::List(out)));
    }
    report.finish();
    Ok(())
}

fn fresh(text: &str) -> Value {
    Value::Str(Rc::new(PyStr {
        text: text.to_owned(),
        interned: false,
    }))
}

/// `_large_value` of the target.
fn large_value(shape: &str, count: i64) -> Value {
    match shape {
        "ints" => Value::list((0..count).map(Value::int).collect()),
        "strs" => Value::list(
            (0..count)
                .map(|index| fresh(&format!("{index:06}").repeat(40)))
                .collect(),
        ),
        "str" => fresh(
            &(0..count)
                .map(|index| char::from(b'a' + (index % 26) as u8))
                .collect::<String>(),
        ),
        "bytes" => Value::bytes(
            &(0..count)
                .map(|index| (index % 251) as u8)
                .collect::<Vec<_>>(),
        ),
        "dict" => Value::dict(
            (0..count)
                .map(|index| (fresh(&format!("k{index}")), Value::int(index)))
                .collect(),
        ),
        "shared" => {
            let text = fresh("shared text");
            Value::list((0..count).map(|_| text.clone()).collect())
        }
        "nested" => {
            let mut value = Value::list(Vec::new());
            for _ in 0..count {
                value = Value::list(vec![value]);
            }
            value
        }
        "tuples" => Value::list(
            (0..count)
                .map(|index| Value::tuple(vec![Value::int(index), Value::int(-index)]))
                .collect(),
        ),
        other => panic!("unknown shape {other}"),
    }
}

#[test]
fn dumps_of_large_values() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("database/core/pickle/dumps_large")?.calls {
        let value = large_value(call.arg("shape")?.as_str()?, call.arg("count")?.as_i64()?);
        report.add(call.compare_outcome(bytes_outcome(pickle::dumps(&value, protocol(call)?))));
    }
    report.finish();
    Ok(())
}

#[test]
fn loads_of_hand_made_streams() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("database/core/pickle/loads")?.calls {
        let data = call.arg("data")?.as_bytes()?;
        report.add(call.compare_outcome(pickle::loads(data).map(|v| common::describe(&v))));
    }
    report.finish();
    Ok(())
}

#[test]
fn loads_of_pickles_and_prefixes() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("database/core/pickle/loads_each")?.calls {
        let mut out = Vec::new();
        for data in call.arg("data")?.as_list()? {
            out.push(match pickle::loads(data.as_bytes()?) {
                Ok(value) => Golden::map([("value", common::describe(&value))]),
                Err(error) => error_node(error.class_name(), &error.to_string()),
            });
        }
        report.add(call.compare_result(Golden::List(out)));
    }
    report.finish();
    Ok(())
}

// ---------------------------------------------------------------- timestamps

/// The context of the recorder: `TZ=UTC`, the bundled zone data, a frozen clock.
fn recorder_context<T>(f: impl FnOnce() -> T) -> T {
    use eos_time::context::{Clock, Context, Environ, with_context};
    use eos_time::tzdb::TzSource;
    let context = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(0));
    with_context(context, f)
}

fn timestamp_of(desc: &Golden) -> Result<Timestamp, Error> {
    Ok(match desc {
        Golden::Str(name) if name == "UNBOUND_START" => Timestamp::Start,
        Golden::Str(name) if name == "UNBOUND_END" => Timestamp::End,
        other => Timestamp::at(other.get("ts")?.as_str()?),
    })
}

#[test]
fn timestamp_comparisons() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("database/core/timestamp/compare")?.calls {
        let a = timestamp_of(call.arg("left")?)?;
        let b = timestamp_of(call.arg("right")?)?;
        let equal = a.text() == b.text();
        report.add(call.compare_result(Golden::list([
            a.lt(&b),
            a.le(&b),
            a.gt(&b),
            a.ge(&b),
            equal,
            !equal,
            equal,
        ])));
    }
    for call in &Case::load("database/core/timestamp/compare_key")?.calls {
        let key = call.arg("key")?.as_bytes()?;
        let b = timestamp_of(call.arg("right")?)?;
        let results = [
            timestamp::Op::Lt,
            timestamp::Op::Le,
            timestamp::Op::Gt,
            timestamp::Op::Ge,
        ]
        .map(|op| match Timestamp::bytes_op(key, op, &b) {
            Ok(result) => Golden::Bool(result),
            Err(error) => error_node(error.kind.name(), &error.message),
        });
        report.add(call.compare_result(Golden::List(results.to_vec())));
    }
    report.finish();
    Ok(())
}

#[test]
fn bisect_over_timestamps() -> Result<(), Error> {
    let mut report = Report::new();
    for (name, function) in [
        (
            "database/core/timestamp/bisect_left",
            timestamp::bisect_left as fn(&[Timestamp], &Timestamp) -> usize,
        ),
        (
            "database/core/timestamp/bisect_right",
            timestamp::bisect_right,
        ),
    ] {
        for call in &Case::load(name)?.calls {
            let items = call
                .arg("items")?
                .as_list()?
                .iter()
                .map(timestamp_of)
                .collect::<Result<Vec<_>, _>>()?;
            let x = timestamp_of(call.arg("x")?)?;
            report.add(call.compare_result(function(&items, &x) as i64));
        }
    }
    report.finish();
    Ok(())
}

fn from_datetime_of(desc: &Golden) -> Result<Result<String, eos_time::error::PyError>, Error> {
    Ok(match dates::decode(desc)? {
        Input::DateTime(dt) => Timestamp::from_datetime(Some(&dt)).map(|t| t.text().to_owned()),
        Input::None => Timestamp::from_datetime(None).map(|t| t.text().to_owned()),
        other => return Err(common::err(format!("not a date-time: {other:?}"))),
    })
}

#[test]
fn timestamp_from_datetime() -> Result<(), Error> {
    recorder_context(|| {
        let mut report = Report::new();
        for call in &Case::load("database/core/timestamp/from_datetime")?.calls {
            report.add(call.compare_outcome(from_datetime_of(call.arg("dt")?)?));
        }
        for call in &Case::load("database/core/timestamp/from_datetime_each")?.calls {
            let mut out = Vec::new();
            for dt in call.arg("dts")?.as_list()? {
                out.push(match from_datetime_of(dt)? {
                    Ok(text) => Golden::Str(text),
                    Err(error) => error_node(error.kind.name(), &error.message),
                });
            }
            report.add(call.compare_result(Golden::List(out)));
        }
        report.finish();
        Ok(())
    })
}

#[test]
fn timestamp_to_datetime_and_after() -> Result<(), Error> {
    recorder_context(|| {
        let mut report = Report::new();
        for call in &Case::load("database/core/timestamp/to_datetime")?.calls {
            let ts = timestamp_of(call.arg("text")?)?;
            report.add(
                call.compare_outcome(ts.to_datetime().and_then(|dt| dates::encode_datetime(&dt))),
            );
        }
        for call in &Case::load("database/core/timestamp/timestamp_after")?.calls {
            let ts = Timestamp::at(call.arg("text")?.as_str()?);
            report.add(call.compare_outcome(ts.after().map(|t| t.text().to_owned())));
        }
        report.finish();
        Ok(())
    })
}

#[test]
fn timestamp_keys_and_repr() -> Result<(), Error> {
    recorder_context(|| {
        let mut report = Report::new();
        for call in &Case::load("database/core/timestamp/key_to_timestamp")?.calls {
            let key = call.arg("key")?.as_bytes()?;
            report.add(call.compare_outcome(Timestamp::from_key(key).map(|t| t.text().to_owned())));
        }
        for call in &Case::load("database/core/timestamp/key_from_timestamp")?.calls {
            let ts = timestamp_of(call.arg("ts")?)?;
            report.add(call.compare_result(Golden::Bytes(ts.key())));
        }
        for call in &Case::load("database/core/timestamp/timestamp_repr")?.calls {
            let ts = timestamp_of(call.arg("ts")?)?;
            report.add(call.compare_result(Golden::list([ts.repr(), ts.text().to_owned()])));
        }
        report.finish();
        Ok(())
    })
}

// ---------------------------------------------------------------- compression

#[test]
fn compression_helpers() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("database/core/compression/serialize_data")?.calls {
        let data = call.arg("data")?.as_bytes()?;
        let level = call.arg("compression_level")?.as_i64()?;
        let mtime = call.arg("mtime")?.as_f64()?;
        report.add(call.compare_outcome(serialize_data(data, level, mtime).map(Golden::Bytes)));
    }
    for call in &Case::load("database/core/compression/serialize_data_each")?.calls {
        let count = call.sweep_count()?;
        let data = call.arg("data")?.as_list()?;
        let levels = call.arg("levels")?.as_list()?;
        let mtimes = call.arg("mtimes")?.as_list()?;
        let mut out = Vec::new();
        for index in 0..count {
            out.push(Golden::Bytes(
                serialize_data(
                    data[index].as_bytes()?,
                    levels[index].as_i64()?,
                    mtimes[index].as_f64()?,
                )
                .map_err(|e| common::err(e.to_string()))?,
            ));
        }
        report.add(call.compare_result(Golden::List(out)));
    }
    for call in &Case::load("database/core/compression/deserialize_data")?.calls {
        let data = call.arg("data")?.as_bytes()?;
        report.add(call.compare_outcome(deserialize_data(data).map(Golden::Bytes)));
    }
    report.finish();
    Ok(())
}

#[test]
fn zlib_is_the_version_of_the_reference() {
    assert_eq!(eos_database::compression::zlib_version(), "1.3.1");
}
