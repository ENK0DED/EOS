//! `archive_raw` on archives that hold values nested far deeper than JSON gives: eos-pydantic
//! compares, clones and drops a `Value` by recursion, so these run on a 2 MiB stack.

use eos_elecprice::calibration;
use eos_pydantic::value::{Dict, Value, py_eq};
use eos_time::datetimeutil::{Input, to_iso_date};

/// `depth` tuples around `leaf`, built without recursion.
fn tuples(depth: usize, leaf: Value) -> Value {
    (0..depth).fold(leaf, |inner, _| Value::Tuple(vec![inner]))
}

/// `depth` dicts `{"x": ...}` around `leaf`, built without recursion.
fn dicts(depth: usize, leaf: Value) -> Value {
    (0..depth).fold(leaf, |inner, _| {
        let mut dict = Dict::new();
        dict.insert("x".into(), inner);
        Value::Dict(dict)
    })
}

/// Drops a value without recursion: dropping a `Value` recurses (eos-pydantic).
fn dismantle(value: Value) {
    let mut todo = vec![value];
    while let Some(value) = todo.pop() {
        match value {
            Value::List(items)
            | Value::Tuple(items)
            | Value::Set(items)
            | Value::FrozenSet(items) => todo.extend(items),
            Value::Dict(dict) => {
                for (key, item) in dict.into_pairs() {
                    todo.push(key);
                    todo.push(item);
                }
            }
            _ => {}
        }
    }
}

/// Builds a value on a thread with a large stack: `Dict::insert` compares deep keys by
/// recursion.
fn built_on_a_large_stack(build: impl FnOnce() -> Value + Send + 'static) -> Value {
    let worker = std::thread::Builder::new().stack_size(1 << 30).spawn(build);
    worker
        .map(std::thread::JoinHandle::join)
        .expect("the builder starts")
        .expect("the builder returns")
}

/// Runs `check` on a thread with a 2 MiB stack.
fn on_small_stack(check: impl FnOnce() + Send + 'static) {
    let worker = std::thread::Builder::new().stack_size(2 << 20).spawn(check);
    let joined = worker.map(std::thread::JoinHandle::join);
    assert!(matches!(joined, Ok(Ok(()))), "the worker failed");
}

/// `archive_raw(archive, [[1.0] * hours] * 5, hours of 2026-01-01, "2026-01-01",
/// basis_version="b", model_month="m", issued_at=hours[0], origin="live")`.
fn add_a_day(archive: &mut Value) -> Result<bool, eos_elecprice::Error> {
    let day = Input::Str("2026-01-01".into());
    let hours: Vec<Input> = calibration::hours(&to_iso_date(&day).expect("a day"))?
        .into_iter()
        .map(Input::DateTime)
        .collect();
    let raw = vec![vec![1.0; hours.len()]; 5];
    calibration::archive_raw(archive, &raw, &hours, &day, "b", "m", &hours[0], "live")
}

/// The keys of the archive's top level and of its entries, in order, as short texts.
fn shape(archive: &Value) -> Vec<String> {
    let Value::Dict(dict) = archive else {
        return vec![archive.type_name()];
    };
    let mut keys = Vec::new();
    for (key, value) in dict.iter() {
        keys.push(match key {
            Value::Str(text) => text.clone(),
            Value::Tuple(_) => "a tuple".to_owned(),
            other => other.type_name(),
        });
        if py_eq(key, &Value::from("entries"))
            && let Value::Dict(entries) = value
        {
            keys.extend(
                entries
                    .iter()
                    .map(|(day, _)| format!("entry {}", day.repr())),
            );
        }
    }
    keys
}

/// The review's input: `new_archive("b")` and then two keys of `depth` nested tuples
/// around 0 and 1. Python returns True and keeps both keys after the entries; the port
/// adds the day to the entries in place and compares no other key.
#[test]
fn deep_keys_after_the_entries_on_a_small_stack() {
    for depth in [12_000, 50_000] {
        let archive = built_on_a_large_stack(move || {
            let Ok(Value::Dict(mut dict)) = calibration::new_archive("b") else {
                panic!("an archive");
            };
            for i in [0_i64, 1] {
                dict.insert(tuples(depth, i.into()), (i + 1).into());
            }
            Value::Dict(dict)
        });
        on_small_stack(move || {
            let mut archive = archive;
            assert_eq!(add_a_day(&mut archive), Ok(true), "{depth}");
            assert_eq!(
                shape(&archive),
                [
                    "schema_version",
                    "basis_version",
                    "entries",
                    "entry '2026-01-01'",
                    "a tuple",
                    "a tuple"
                ],
                "{depth}"
            );
            dismantle(archive);
        });
    }
}

/// An archive whose entries hold a value of `depth` nested dicts, with a key `"tail"`
/// after the entries if `tail`.
fn deep_entries(depth: usize, tail: bool) -> Value {
    built_on_a_large_stack(move || {
        let Ok(Value::Dict(mut dict)) = calibration::new_archive("b") else {
            panic!("an archive");
        };
        let mut entries = Dict::new();
        entries.insert("x".into(), dicts(depth, 0.into()));
        dict.insert("entries".into(), Value::Dict(entries));
        if tail {
            dict.insert("tail".into(), 1.into());
        }
        Value::Dict(dict)
    })
}

/// Deep entries that are the last key take the day as they are; with a key after them the
/// port would have to copy and drop them by recursion (`Dict` has no mutable lookup), so
/// it refuses and leaves the archive unchanged. Python returns True in both.
#[test]
fn deep_entries_on_a_small_stack() {
    for depth in [12_000, 50_000] {
        let last = deep_entries(depth, false);
        let before_tail = deep_entries(depth, true);
        on_small_stack(move || {
            let mut archive = last;
            assert_eq!(add_a_day(&mut archive), Ok(true), "{depth}");
            assert_eq!(
                shape(&archive),
                [
                    "schema_version",
                    "basis_version",
                    "entries",
                    "entry 'x'",
                    "entry '2026-01-01'"
                ],
                "{depth}"
            );
            dismantle(archive);
            let mut archive = before_tail;
            let refused = add_a_day(&mut archive).map_err(|error| (error.class, error.message));
            let message = "archive entries nested deeper than 500 levels with keys after them \
                           are not ported";
            assert_eq!(
                refused,
                Err(("NotImplementedError", message.to_owned())),
                "{depth}"
            );
            assert_eq!(
                shape(&archive),
                [
                    "schema_version",
                    "basis_version",
                    "entries",
                    "entry 'x'",
                    "tail"
                ],
                "{depth}"
            );
            dismantle(archive);
        });
    }
}
