//! Replays the golden cases of `appliancemasks.py` (`parity/targets/appliancemasks.py`).

mod dates;

use std::collections::BTreeSet;

use dates::{context, datetime, encode_duration, int, map, plain_window};
use eos_appliance::appliancemasks::{self, MINUTE, OrderMasks, SECOND, allows};
use eos_parity::{Call, Case, Error, Mismatch, Report, Value};
use eos_time::context::with_context;
use eos_timewindow::configabc::TimeWindow;

/// Replays every call of the case `name` in the context of the call; `run` compares.
fn replay(
    name: &str,
    run: impl Fn(&Call) -> Result<Result<(), Mismatch>, Error>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let outcome = with_context(context(call)?, || run(call))?;
        report.add(outcome);
    }
    report.finish();
    Ok(())
}

fn windows(value: &Value) -> Result<Vec<TimeWindow>, Error> {
    value.as_list()?.iter().map(plain_window).collect()
}

fn i128_value(value: &Value) -> Result<i128, Error> {
    Ok(i128::from(value.as_i64()?))
}

/// An int of the recording: the moments and masks fit 64 bits.
fn int128(value: i128) -> Result<Value, Error> {
    i64::try_from(value)
        .map(int)
        .map_err(|_| Error::Value(format!("{value} does not fit 64 bits")))
}

fn mask(value: u64) -> Result<Value, Error> {
    i64::try_from(value)
        .map(int)
        .map_err(|_| Error::Value(format!("mask {value} does not fit 64 bits")))
}

fn masks(set: &BTreeSet<u64>) -> Result<Value, Error> {
    Ok(Value::List(
        set.iter().map(|&m| mask(m)).collect::<Result<_, _>>()?,
    ))
}

#[test]
fn constants_match_python() -> Result<(), Error> {
    let case = Case::load("appliance/masks/constants")?;
    let mut report = Report::new();
    for call in &case.calls {
        let actual = map(vec![
            ("SECOND", int128(SECOND)?),
            ("MINUTE", int128(MINUTE)?),
        ]);
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn us_matches_python() -> Result<(), Error> {
    replay("appliance/masks/us", |call| {
        let moment = datetime(call.arg("moment")?)?;
        let actual = appliancemasks::us(&moment);
        Ok(match actual {
            Ok(us) => call.compare_result(int128(us)?),
            Err(e) => call.compare_outcome::<Value, _>(Err(e)),
        })
    })
}

#[test]
fn allows_matches_python() -> Result<(), Error> {
    let case = Case::load("appliance/masks/allows")?;
    let mut report = Report::new();
    for call in &case.calls {
        let intervals = call
            .arg("intervals")?
            .as_list()?
            .iter()
            .map(|pair| {
                let pair = pair.as_list()?;
                Ok((i128_value(&pair[0])?, i128_value(&pair[1])?))
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let actual = allows(
            &intervals,
            i128_value(call.arg("start")?)?,
            i128_value(call.arg("run")?)?,
            call.arg("merge")?.as_bool()?,
        );
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn openings_match_python() -> Result<(), Error> {
    replay("appliance/masks/openings", |call| {
        let windows = windows(call.arg("windows")?)?;
        let day = datetime(call.arg("day")?)?;
        Ok(match OrderMasks::openings(&windows, &day) {
            Ok(openings) => {
                let mut out = Vec::with_capacity(openings.len());
                for (opening, closing) in openings {
                    out.push(Value::List(vec![int128(opening)?, int128(closing)?]));
                }
                call.compare_result(Value::List(out))
            }
            Err(e) => call.compare_outcome::<Value, _>(Err(e)),
        })
    })
}

#[test]
fn order_masks_fields_match_python() -> Result<(), Error> {
    replay("appliance/masks/order_masks_fields", |call| {
        let run_seconds = call.arg("run_seconds")?.as_f64()?;
        let none: Option<&[TimeWindow]> = None;
        let cycles: Vec<Vec<TimeWindow>> = Vec::new();
        Ok(match OrderMasks::new(none, &cycles, run_seconds) {
            Ok(masks) => {
                let duration = encode_duration(&masks.duration)
                    .map_err(|e| Error::Value(format!("encoding raised {e}")))?;
                call.compare_result(map(vec![
                    ("run", int128(masks.run)?),
                    ("duration", duration),
                    ("samples", int128(masks.samples)?),
                ]))
            }
            Err(e) => call.compare_outcome::<Value, _>(Err(e)),
        })
    })
}

/// The outcome of one call on the masks: a value, or the error of the reference.
enum Outcome {
    Value(Value),
    Raised(eos_timewindow::Error),
}

fn run_call(masks: &mut OrderMasks, call: &Value) -> Result<Outcome, Error> {
    let items = call.as_list()?;
    let name = items[0].as_str()?;
    let raised = |e: eos_timewindow::Error| Ok(Outcome::Raised(e));
    match name {
        "of_run" => match masks.of_run(&datetime(&items[1])?) {
            Ok(set) => Ok(Outcome::Value(self::masks(&set)?)),
            Err(e) => raised(e),
        },
        "of_samples" => {
            let midnight = datetime(&items[1])?;
            let now = datetime(&items[2])?;
            match masks.of_samples(&midnight, &now, i128_value(&items[3])?) {
                Ok(set) => Ok(Outcome::Value(self::masks(&set)?)),
                Err(e) => raised(e),
            }
        }
        "of_past" => {
            let midnight = datetime(&items[1])?;
            let now = datetime(&items[2])?;
            match masks.of_past(&midnight, &now) {
                Ok(set) => Ok(Outcome::Value(self::masks(&set)?)),
                Err(e) => raised(e),
            }
        }
        "whole" => match masks.whole(&datetime(&items[1])?) {
            Ok(m) => Ok(Outcome::Value(mask(m)?)),
            Err(e) => raised(e),
        },
        "stretches" => {
            let first = datetime(&items[1])?;
            let (step, count, run) = (
                i128_value(&items[2])?,
                i128_value(&items[3])?,
                i128_value(&items[4])?,
            );
            match masks.stretches(&first, step, count, run) {
                Ok((starts, points)) => {
                    let starts = starts.into_iter().map(int128).collect::<Result<_, _>>()?;
                    let points = points.into_iter().map(mask).collect::<Result<_, _>>()?;
                    Ok(Outcome::Value(Value::List(vec![
                        Value::List(starts),
                        Value::List(points),
                    ])))
                }
                Err(e) => raised(e),
            }
        }
        "days" => Ok(Outcome::Value(Value::List(
            masks.midnights().map(int128).collect::<Result<_, _>>()?,
        ))),
        other => Err(Error::Value(format!("unknown call {other}"))),
    }
}

/// `order_masks`: the constructor and the calls in order, until the first error.
fn order_masks(call: &Call) -> Result<Result<(), Mismatch>, Error> {
    let shared = match call.arg("shared")? {
        Value::Null => None,
        value => Some(windows(value)?),
    };
    let cycles = call
        .arg("cycles")?
        .as_list()?
        .iter()
        .map(windows)
        .collect::<Result<Vec<_>, _>>()?;
    let run_seconds = call.arg("run_seconds")?.as_f64()?;
    let mut masks = match OrderMasks::new(shared.as_deref(), &cycles, run_seconds) {
        Ok(masks) => masks,
        Err(e) => return Ok(call.compare_outcome::<Value, _>(Err(e))),
    };
    let mut out = Vec::new();
    for item in call.arg("calls")?.as_list()? {
        match run_call(&mut masks, item)? {
            Outcome::Value(value) => out.push(value),
            Outcome::Raised(e) => return Ok(call.compare_outcome::<Value, _>(Err(e))),
        }
    }
    Ok(call.compare_result(Value::List(out)))
}

#[test]
fn order_masks_match_python() -> Result<(), Error> {
    replay("appliance/masks/order_masks", order_masks)
}

#[test]
fn order_masks_edges_match_python() -> Result<(), Error> {
    replay("appliance/masks/order_masks_edges", order_masks)
}

#[test]
fn order_masks_sweep_matches_python() -> Result<(), Error> {
    replay("appliance/masks/order_masks_sweep", order_masks)
}
