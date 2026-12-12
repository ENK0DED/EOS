//! Replays the golden cases of `parity/targets/thermaldiagnostics.py`.

mod common;
mod support;

use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::value::Value;
use eos_thermal::thermaldiagnostics::{calculate_dew_point, planning_components};
use support::{setup, value};

#[test]
fn planning_components_of_weather() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermaldiagnostics/planning_components")?.calls {
        let Value::List(rows) = value(call.arg("weather")?) else {
            return Err(setup("the weather is a list"));
        };
        let rows = rows
            .into_iter()
            .map(|row| match row {
                Value::Dict(dict) => Ok(dict),
                _ => Err(setup("a weather row is a dict")),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let outcome = planning_components(
            call.arg("mode")?.as_str()?,
            &value(call.arg("model")?),
            &rows,
            &value(call.arg("maximum_w")?),
            &value(call.arg("minimum_w")?),
            call.arg("distribution")?.as_str()?,
        )
        .map(|result| common::encode(&result));
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn dew_points() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermaldiagnostics/calculate_dew_point")?.calls {
        let outcome = calculate_dew_point(
            &value(call.arg("temperature_c")?),
            &value(call.arg("relative_humidity")?),
        )
        .map(Golden::Float);
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn dew_point_sweep() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermaldiagnostics/calculate_dew_point_sweep")?.calls {
        let temperatures = call.arg("temperature_c")?.to_f64s()?;
        let humidities = call.arg("relative_humidity")?.to_f64s()?;
        let results = (0..call.sweep_count()?)
            .map(|i| {
                match calculate_dew_point(
                    &Value::Float(temperatures[i]),
                    &Value::Float(humidities[i]),
                ) {
                    Ok(dew) => Golden::Float(dew),
                    Err(error) => support::error_element(&error),
                }
            })
            .collect();
        report.add(call.compare_result(Golden::List(results)));
    }
    report.finish();
    Ok(())
}
