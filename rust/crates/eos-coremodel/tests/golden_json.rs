//! Replays the golden cases of `parity/targets/coremodeljson.py`: `json.dumps(...,
//! default=str)` and `json.loads` of CPython, which `PydanticBaseModel` uses for its JSON.

mod common;

use common::{decode, encode};
use eos_coremodel::error::PyResult;
use eos_coremodel::pyjson::{self, DumpsOptions, Indent, JsonDefault};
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
            other => Some(Indent::Width(other.as_i64()?)),
        };
        let options = DumpsOptions {
            indent,
            default: JsonDefault::Str,
            ..DumpsOptions::default()
        };
        report.add(call.compare_outcome(pyjson::dumps(&data, &options)));
    }
    report.finish();
    Ok(())
}

/// `identity` of the recorder: returns its argument.
fn identity(value: &Value) -> PyResult<Value> {
    Ok(value.clone())
}

/// `wrap` of the recorder: returns a new list holding its argument.
fn wrap(value: &Value) -> PyResult<Value> {
    Ok(Value::List(vec![value.clone()]))
}

#[test]
fn json_dumps_with_options() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/json/json_dumps_options")?.calls {
        let data = decode(call.arg("data")?);
        let mut options = DumpsOptions::default();
        for (name, value) in call.arg("options")?.as_map()?.iter() {
            match name.as_str() {
                "skipkeys" => options.skipkeys = value.as_bool()?,
                "ensure_ascii" => options.ensure_ascii = value.as_bool()?,
                "check_circular" => options.check_circular = value.as_bool()?,
                "allow_nan" => options.allow_nan = value.as_bool()?,
                "sort_keys" => options.sort_keys = value.as_bool()?,
                "indent" => {
                    options.indent = Some(match value {
                        Golden::Str(text) => Indent::Text(text.clone()),
                        other => Indent::Width(other.as_i64()?),
                    });
                }
                "separators" => {
                    let [item, key] = value.as_list()? else {
                        panic!("two separators");
                    };
                    options.separators =
                        Some((item.as_str()?.to_owned(), key.as_str()?.to_owned()));
                }
                "default" => {
                    options.default = match value.as_str()? {
                        "none" => JsonDefault::Raise,
                        "str" => JsonDefault::Str,
                        "identity" => JsonDefault::Function(&identity),
                        "wrap" => JsonDefault::Function(&wrap),
                        other => panic!("default {other}"),
                    };
                }
                other => panic!("option {other}"),
            }
        }
        report.add(call.compare_outcome(pyjson::dumps(&data, &options)));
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
        let options = DumpsOptions {
            default: JsonDefault::Str,
            ..DumpsOptions::default()
        };
        report.add(call.compare_outcome(pyjson::dumps(&value, &options)));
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

#[test]
fn list_sort_leaves_the_list_of_python_when_a_comparison_raises() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("coremodel/json/list_sort_raising")?.calls {
        let values: Vec<i64> = call
            .arg("values")?
            .as_list()?
            .iter()
            .map(Golden::as_i64)
            .collect::<Result<_, _>>()?;
        let stop = call.arg("stop")?.as_i64()?;
        let mut items: Vec<(i64, i64)> = values.iter().copied().zip(0..).collect();
        let mut calls = 0;
        let sorted = pysort::sort(&mut items, |a, b| {
            calls += 1;
            if calls == stop {
                return Err(eos_coremodel::error::PyError::value("stop"));
            }
            Ok(a.0 < b.0)
        });
        let error = sorted
            .err()
            .map_or(Golden::Null, |error| Golden::from(error.message));
        report.add(call.compare_result(Golden::map([
            ("compared", Golden::from(calls)),
            ("error", error),
            (
                "order",
                Golden::list(items.iter().map(|item| Golden::from(item.1))),
            ),
        ])));
    }
    report.finish();
    Ok(())
}
