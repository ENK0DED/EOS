//! Replays the golden cases of `appliancehistory.py` (`parity/targets/appliancehistory.py`).

mod ints;

use eos_appliance::appliancehistory::{
    CountValue, MAX_EXACT_APPLIANCES, MAX_EXACT_CYCLES, MAX_ORDER_SETS, OpenOrders, count_of_day,
    exact_rule_applies, run_ends, safe_choices, touched_orders,
};
use eos_appliance::pynum::{Int, Mask};
use eos_parity::{Call, Case, Error, Map, Mismatch, Report, Value};
use eos_time::error::PyError;
use eos_time::pyint::BigInt;
use ints::{int_of, int_value, mask_of, mask_set, mask_value};

fn replay(
    name: &str,
    run: impl Fn(&Call) -> Result<Result<(), Mismatch>, Error>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        report.add(run(call)?);
    }
    report.finish();
    Ok(())
}

fn object(entries: Vec<(&str, Value)>) -> Value {
    let mut map = Map::new();
    for (key, value) in entries {
        map.insert(key.to_owned(), value);
    }
    Value::Map(map)
}

fn sets(value: &Value) -> Result<Vec<std::collections::BTreeSet<Mask>>, Error> {
    value.as_list()?.iter().map(mask_set).collect()
}

fn bools(values: &[bool]) -> Value {
    Value::List(values.iter().map(|&b| Value::Bool(b)).collect())
}

#[test]
fn constants_match_python() -> Result<(), Error> {
    replay("appliance/history/constants", |call| {
        Ok(call.compare_result(object(vec![
            ("MAX_EXACT_CYCLES", Value::Int(MAX_EXACT_CYCLES)),
            ("MAX_ORDER_SETS", Value::Int(MAX_ORDER_SETS)),
            ("MAX_EXACT_APPLIANCES", Value::Int(MAX_EXACT_APPLIANCES)),
        ])))
    })
}

#[test]
fn exact_rule_applies_matches_python() -> Result<(), Error> {
    replay("appliance/history/exact_rule_applies", |call| {
        Ok(call.compare_outcome(exact_rule_applies(&int_of(call.arg("num_orders")?)?)))
    })
}

#[test]
fn safe_choices_match_python() -> Result<(), Error> {
    replay("appliance/history/safe_choices", |call| {
        let actual = safe_choices(
            call.arg("num_orders")?.as_i64()?,
            &sets(call.arg("known")?)?,
            &int_of(call.arg("unknown")?)?,
            &mask_set(call.arg("possible")?)?,
        );
        Ok(call.compare_outcome(actual.map(|safe| bools(&safe))))
    })
}

#[test]
fn touched_orders_match_python() -> Result<(), Error> {
    replay("appliance/history/touched_orders", |call| {
        let touched = touched_orders(
            &sets(call.arg("known")?)?,
            &int_of(call.arg("unknown")?)?,
            &mask_set(call.arg("possible")?)?,
        );
        Ok(call.compare_result(mask_value(&touched)))
    })
}

#[test]
fn open_orders_match_python() -> Result<(), Error> {
    replay("appliance/history/open_orders", |call| {
        let safe = match call.arg("safe")? {
            Value::Null => None,
            value => Some(
                value
                    .as_list()?
                    .iter()
                    .map(Value::as_bool)
                    .collect::<Result<Vec<_>, _>>()?,
            ),
        };
        let orders = OpenOrders {
            num_orders: int_of(call.arg("num_orders")?)?,
            left: int_of(call.arg("left")?)?,
            touched: mask_of(call.arg("touched")?)?,
            safe,
        };
        let mut allowed = Vec::new();
        for choice in call.arg("choices")?.as_list()? {
            match orders.allows(&mask_of(choice)?) {
                Ok(b) => allowed.push(Value::Bool(b)),
                Err(e) => return Ok(call.compare_outcome::<Value, PyError>(Err(e))),
            }
        }
        Ok(call.compare_result(object(vec![
            ("allows", Value::List(allowed)),
            ("most", int_value(&orders.most())),
        ])))
    })
}

#[test]
fn open_orders_of_history_match_python() -> Result<(), Error> {
    replay("appliance/history/open_orders_of_history", |call| {
        let num_orders = call.arg("num_orders")?.as_i64()?;
        let left = int_of(call.arg("left")?)?;
        let known = sets(call.arg("known")?)?;
        let unknown = int_of(call.arg("unknown")?)?;
        let possible = mask_set(call.arg("possible")?)?;
        let strict = OpenOrders {
            touched: touched_orders(&known, &unknown, &possible),
            ..OpenOrders::new(Int::from(num_orders), left.clone())
        };
        let safe = match safe_choices(num_orders, &known, &unknown, &possible) {
            Ok(safe) => safe,
            Err(e) => return Ok(call.compare_outcome::<Value, PyError>(Err(e))),
        };
        let exact = OpenOrders {
            safe: Some(safe),
            ..OpenOrders::new(Int::from(num_orders), left)
        };
        let mut rules = Vec::new();
        for (rule, orders) in [("strict", &strict), ("exact", &exact)] {
            let mut allowed = Vec::new();
            for choice in 0..1_u64 << num_orders {
                match orders.allows(&Mask::from_u64(choice)) {
                    Ok(true) => allowed.push(mask_value(&Mask::from_u64(choice))),
                    Ok(false) => {}
                    Err(e) => return Ok(call.compare_outcome::<Value, PyError>(Err(e))),
                }
            }
            rules.push((
                rule,
                object(vec![
                    ("most", int_value(&orders.most())),
                    ("allowed", Value::List(allowed)),
                ]),
            ));
        }
        Ok(call.compare_result(object(rules)))
    })
}

#[test]
fn run_ends_match_python() -> Result<(), Error> {
    replay("appliance/history/run_ends", |call| {
        let reports = call
            .arg("reports")?
            .as_list()?
            .iter()
            .map(|pair| {
                let pair = pair.as_list()?;
                Ok((pair[0].as_f64()?, pair[1].as_f64()?))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let finished = call
            .arg("finished")?
            .as_list()?
            .iter()
            .map(Value::as_f64)
            .collect::<Result<Vec<_>, _>>()?;
        let actual = run_ends(&reports, &finished, call.arg("duration")?.as_f64()?).map(|ends| {
            Value::List(
                ends.into_iter()
                    .map(|(start, end)| Value::List(vec![Value::Float(start), Value::Float(end)]))
                    .collect(),
            )
        });
        Ok(call.compare_outcome(actual))
    })
}

fn count_value(value: &Value) -> Result<CountValue, Error> {
    Ok(match value {
        Value::Null => CountValue::None,
        Value::Bool(b) => CountValue::Bool(*b),
        Value::Int(i) => CountValue::Int(BigInt::from_i128(i128::from(*i))),
        Value::Float(f) => CountValue::Float(*f),
        Value::Str(s) => CountValue::Str(s.clone()),
        Value::List(_) => CountValue::Other,
        Value::Map(_) => CountValue::Int(int_of(value)?.to_big()),
        other => return Err(Error::Value(format!("count {}", other.describe()))),
    })
}

#[test]
fn count_of_day_matches_python() -> Result<(), Error> {
    replay("appliance/history/count_of_day", |call| {
        let values = call
            .arg("values")?
            .as_list()?
            .iter()
            .map(count_value)
            .collect::<Result<Vec<_>, _>>()?;
        let actual =
            count_of_day(&values, &int_of(call.arg("num_cycles")?)?).map(|(count, reason)| {
                Value::List(vec![
                    count.as_ref().map_or(Value::Null, int_value),
                    reason.map_or(Value::Null, |r| Value::Str(r.to_owned())),
                ])
            });
        Ok(call.compare_outcome(actual))
    })
}
