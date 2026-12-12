//! Replays the golden cases of `parity/targets/coremodeljson.py`: `json.dumps(...,
//! default=str)` and `json.loads` of CPython, which `PydanticBaseModel` uses for its JSON.

mod common;

use common::{decode, encode};
use eos_coremodel::pyjson;
use eos_coremodel::pysort;
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::value::{Dict, Value};

#[test]
fn json_dumps_with_default_str() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/json/json_dumps")?.calls {
        let data = decode(call.arg("data")?);
        let indent = match call.arg("indent")? {
            Golden::Null => None,
            other => Some(other.as_i64()?),
        };
        report.add(call.compare_outcome(pyjson::dumps(&data, indent, &pyjson::default_str)));
    }
    report.finish();
    Ok(())
}

#[test]
fn json_loads_values_and_errors() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/json/json_loads")?.calls {
        let result = match pyjson::loads(call.arg("text")?.as_str()?) {
            Ok(value) => Ok(encode(&value)),
            // A str with a lone surrogate, which the recorder writes as a marker.
            Err(error) if error.is("LoneSurrogate") => {
                Ok(Golden::list([Golden::from("lone surrogate")]))
            }
            Err(error) => Err(error),
        };
        report.add(call.compare_outcome(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn json_dumps_of_nested_values() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/json/json_dumps_nested")?.calls {
        let depth = usize::try_from(call.arg("depth")?.as_i64()?).unwrap_or(0);
        let list = call.arg("kind")?.as_str()? == "list";
        let mut value = match (call.arg("leaf")?.as_str()?, list) {
            ("int", _) => Value::from(0),
            (_, true) => Value::List(Vec::new()),
            (_, false) => Value::Dict(Dict::new()),
        };
        for _ in 0..depth {
            value = if list {
                Value::List(vec![value])
            } else {
                Value::Dict(Dict::from_str_pairs(vec![("a".to_owned(), value)]))
            };
        }
        report.add(call.compare_outcome(pyjson::dumps(&value, None, &pyjson::default_str)));
        // Taken apart without recursion: dropping 2,000 nested values recursively is
        // close to the stack of a test thread.
        let mut stack = vec![value];
        while let Some(value) = stack.pop() {
            match value {
                Value::List(items) => stack.extend(items),
                Value::Dict(dict) => {
                    stack.extend(dict.into_pairs().into_iter().map(|(_, item)| item))
                }
                _ => {}
            }
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn list_sort_makes_the_comparisons_of_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/json/list_sort_trace")?.calls {
        let values: Vec<i64> = call
            .arg("values")?
            .as_list()?
            .iter()
            .map(Golden::as_i64)
            .collect::<Result<_, _>>()?;
        let count = values.len() as i64;
        let mut items: Vec<(i64, i64)> = values.iter().copied().zip(0..).collect();
        let mut log = Vec::new();
        let sorted = pysort::sort(&mut items, |a, b| {
            log.push(Golden::from(a.1 * count + b.1));
            Ok(a.0 < b.0)
        });
        let result = sorted.map(|()| {
            Golden::map([
                ("comparisons", Golden::list(log)),
                (
                    "order",
                    Golden::list(items.iter().map(|item| Golden::from(item.1))),
                ),
            ])
        });
        report.add(call.compare_outcome(result));
    }
    report.finish();
    Ok(())
}
