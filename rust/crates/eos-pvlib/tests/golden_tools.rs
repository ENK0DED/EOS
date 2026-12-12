//! Replays `pvlib/tools`.

mod common;

use common::unixtime;
use eos_parity::{Case, Error, Report, Value};
use eos_pvlib::tools;

#[test]
fn calendar() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/tools/calendar")?.calls {
        let times = unixtime(call, "unix_seconds")?;
        let civil: Vec<(i64, i64, i64, i64)> =
            times.iter().map(|&time| tools::civil(time)).collect();
        let column = |pick: fn(&(i64, i64, i64, i64)) -> i64| -> Vec<i64> {
            civil.iter().map(pick).collect()
        };
        let day_of_year: Vec<i64> = times.iter().map(|&time| tools::day_of_year(time)).collect();
        let leap: Vec<i64> = times
            .iter()
            .map(|&time| i64::from(tools::is_leap_year(time)))
            .collect();
        report.add(call.compare_result(Value::map([
            ("year", column(|date| date.0)),
            ("month", column(|date| date.1)),
            ("day", column(|date| date.2)),
            ("dayofyear", day_of_year),
            ("is_leap_year", leap),
        ])));
    }
    report.finish();
    Ok(())
}
