//! Replays `pvlib/tools`.

mod common;

use common::{index, times};
use eos_parity::{Case, Error, Report, Value};
use eos_pvlib::times::{self as calendar, DatetimeIndex};

/// Returns the calendar terms of an index as the target records them.
fn calendar_columns(index: &DatetimeIndex) -> Vec<(&'static str, Value)> {
    let civil: Vec<calendar::Civil> = index
        .nanoseconds()
        .iter()
        .map(|&time| calendar::civil(time))
        .collect();
    let column = |pick: fn(&calendar::Civil) -> i64| -> Value {
        Value::from(civil.iter().map(pick).collect::<Vec<i64>>())
    };
    let day_of_year: Vec<i64> = index
        .nanoseconds()
        .iter()
        .map(|&time| calendar::day_of_year(time))
        .collect();
    let leap: Vec<i64> = index
        .nanoseconds()
        .iter()
        .map(|&time| i64::from(calendar::is_leap_year(time)))
        .collect();
    vec![
        ("year", column(|date| date.year)),
        ("month", column(|date| date.month)),
        ("day", column(|date| date.day)),
        ("dayofyear", Value::from(day_of_year)),
        ("is_leap_year", Value::from(leap)),
    ]
}

#[test]
fn calendar() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/tools/calendar")?.calls {
        let index = index(call, "unix_seconds")?;
        report.add(call.compare_result(Value::map(calendar_columns(&index))));
    }
    report.finish();
    Ok(())
}

#[test]
fn calendar_of_time_stamps() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/tools/calendar_of_time_stamps")?.calls {
        let index = times(call)?;
        let mut result = calendar_columns(&index);
        result.push(("unixtime", common::array(&index.unixtime())));
        report.add(call.compare_result(Value::map(result)));
    }
    report.finish();
    Ok(())
}
