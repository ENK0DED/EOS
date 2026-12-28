//! Replays the golden cases of `reserve.py` and `fullcharge.py` that take date-times and
//! time windows (`parity/targets/objectivereserve.py`).

mod dates;

use dates::{
    context, datetime, encode_datetime, encode_opt_datetime, encode_window, number, tuple, windows,
};
use eos_objective::fullcharge::{
    self, Sample, SampleValue, completion_counter_deadline, enforced_full_charge_deadline,
    full_charge_deadline, full_charge_hold_start,
};
use eos_objective::reserve::{
    MarginBattery, default_reserve_time_windows, reserve_load_margin_wh, reserve_window_mask,
    reserve_window_percent,
};
use eos_parity::{Call, Case, Error, Report, Value};
use eos_time::context::with_context;
use eos_time::error::PyError;
use eos_time::pyint::BigInt;
use eos_timewindow::configabc::TimeWindowSequence;

/// Replays every call of the case `name` in the context of the call; `run` compares.
fn replay(
    name: &str,
    run: impl Fn(&Call) -> Result<Result<(), eos_parity::Mismatch>, Error>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let (ctx, _files) = context(call)?;
        let outcome = with_context(ctx, || run(call))?;
        report.add(outcome);
    }
    report.finish();
    Ok(())
}

fn py_value<T>(outcome: Result<T, PyError>) -> Result<T, eos_timewindow::Error> {
    outcome.map_err(eos_timewindow::Error::from)
}

#[test]
fn default_reserve_time_windows_match_python() -> Result<(), Error> {
    replay("objective/reserve/default_reserve_time_windows", |call| {
        let actual = default_reserve_time_windows().and_then(|sequence| {
            let mut out = Vec::new();
            for window in &sequence.windows {
                out.push(py_value(encode_window(window, None))?);
            }
            Ok(Value::List(out))
        });
        Ok(call.compare_outcome(actual))
    })
}

fn sequence(
    call: &Call,
) -> Result<TimeWindowSequence<eos_timewindow::configabc::ValueTimeWindow>, Error> {
    Ok(TimeWindowSequence::new(windows(call.arg("windows")?)?))
}

#[test]
fn reserve_window_mask_matches_python() -> Result<(), Error> {
    replay("objective/reserve/reserve_window_mask", |call| {
        // A plain window is a value window without a value here: `contains` reads the
        // fields of the window only.
        let actual = reserve_window_mask(
            &sequence(call)?,
            &datetime(call.arg("slot0_datetime")?)?,
            call.arg("start_slot")?.as_i64()?,
            call.arg("end_slot")?.as_i64()?,
            number(call.arg("slot_seconds")?)?,
        )
        .map(|mask| Value::List(mask.into_iter().map(Value::Bool).collect()));
        Ok(call.compare_outcome(actual))
    })
}

#[test]
fn reserve_window_percent_matches_python() -> Result<(), Error> {
    replay("objective/reserve/reserve_window_percent", |call| {
        let reserve = match call.arg("reserve_percent")? {
            Value::Null => None,
            other => Some(other.as_f64()?),
        };
        let actual = reserve_window_percent(
            &sequence(call)?,
            reserve,
            &datetime(call.arg("slot0_datetime")?)?,
            call.arg("start_slot")?.as_i64()?,
            call.arg("end_slot")?.as_i64()?,
            number(call.arg("slot_seconds")?)?,
        )
        .map(|percent| {
            Value::List(
                percent
                    .into_iter()
                    .map(|value| value.map_or(Value::Null, Value::Float))
                    .collect(),
            )
        });
        Ok(call.compare_outcome(actual))
    })
}

#[test]
fn reserve_load_margin_wh_matches_python() -> Result<(), Error> {
    replay("objective/reserve/reserve_load_margin_wh", |call| {
        let float = |name: &str| call.arg(name)?.as_f64();
        let battery = MarginBattery {
            reserve_percent: match call.arg("reserve_percent")? {
                Value::Null => None,
                other => Some(other.as_f64()?),
            },
            min_soc_percent: float("min_soc_percent")?,
            max_soc_percent: float("max_soc_percent")?,
            capacity_wh: float("capacity_wh")?,
        };
        let actual = reserve_load_margin_wh(
            &sequence(call)?,
            &battery,
            &datetime(call.arg("slot0_datetime")?)?,
            call.arg("start_slot")?.as_i64()?,
            call.arg("end_slot")?.as_i64()?,
            number(call.arg("slot_seconds")?)?,
            float("first_slot_fraction")?,
        )
        .map(|margin| Value::List(margin.into_iter().map(Value::Float).collect()));
        Ok(call.compare_outcome(actual))
    })
}

/// The samples of a call: the descriptor of the time and the value as it is.
fn samples(call: &Call) -> Result<Vec<Sample>, Error> {
    call.arg("samples")?
        .as_list()?
        .iter()
        .map(|sample| {
            let pair = sample.as_list()?;
            let value = match &pair[1] {
                Value::Null => SampleValue::None,
                Value::Bool(b) => SampleValue::Bool(*b),
                Value::Int(i) => SampleValue::Int(BigInt::from(*i)),
                Value::Float(f) => SampleValue::Float(*f),
                // `{"kind": "bigint", "text": ...}`: an int beyond 64 bits (`py_int`).
                Value::Map(map) if map.get("kind") == Some(&Value::Str("bigint".to_owned())) => {
                    let text = pair[1].get("text")?.as_str()?;
                    let (negative, digits) = match text.strip_prefix('-') {
                        Some(rest) => (true, rest),
                        None => (false, text),
                    };
                    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(Error::Value(format!("bigint {text:?}")));
                    }
                    SampleValue::Int(BigInt::from_ascii_digits(digits.as_bytes(), negative))
                }
                _ => SampleValue::Other,
            };
            Ok((datetime(&pair[0])?, value))
        })
        .collect()
}

fn encode_opt(
    outcome: Result<Option<eos_time::datetime::DateTime>, PyError>,
) -> Result<Value, PyError> {
    outcome.and_then(|dt| encode_opt_datetime(dt.as_ref()))
}

#[test]
fn full_charge_deadline_matches_python() -> Result<(), Error> {
    replay("objective/reserve/full_charge_deadline", |call| {
        let actual = full_charge_deadline(
            &samples(call)?,
            &datetime(call.arg("now")?)?,
            number(call.arg("interval_days")?)?,
            number(call.arg("detect")?)?,
        );
        Ok(call.compare_outcome(encode_opt(actual)))
    })
}

#[test]
fn valid_samples_match_python() -> Result<(), Error> {
    replay("objective/reserve/valid_samples", |call| {
        let actual = fullcharge::valid_samples(&samples(call)?, &datetime(call.arg("now")?)?)
            .and_then(|valid| {
                let mut out = Vec::new();
                for (date, value) in &valid {
                    out.push(tuple(vec![encode_datetime(date)?, Value::Float(*value)]));
                }
                Ok(Value::List(out))
            });
        Ok(call.compare_outcome(actual))
    })
}

#[test]
fn completion_counter_deadline_matches_python() -> Result<(), Error> {
    replay("objective/reserve/completion_counter_deadline", |call| {
        let actual = completion_counter_deadline(
            &samples(call)?,
            &datetime(call.arg("now")?)?,
            number(call.arg("interval_days")?)?,
        );
        Ok(call.compare_outcome(encode_opt(actual)))
    })
}

#[test]
fn full_charge_hold_start_matches_python() -> Result<(), Error> {
    replay("objective/reserve/full_charge_hold_start", |call| {
        let actual = full_charge_hold_start(
            &samples(call)?,
            &datetime(call.arg("now")?)?,
            number(call.arg("detect")?)?,
        );
        Ok(call.compare_outcome(encode_opt(actual)))
    })
}

#[test]
fn enforced_full_charge_deadline_matches_python() -> Result<(), Error> {
    replay("objective/reserve/enforced_full_charge_deadline", |call| {
        let actual = enforced_full_charge_deadline(
            &datetime(call.arg("deadline")?)?,
            &datetime(call.arg("now")?)?,
        )
        .and_then(|dt| encode_datetime(&dt));
        Ok(call.compare_outcome(actual))
    })
}
