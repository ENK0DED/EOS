//! Replays `parity/golden/heatpump/maps`: `evaluate_heat_pump` and
//! `get_heat_pump_operating_points` of `devices/heatpump.py`, and checks the inputs the port
//! refuses because Python's answer depends on object addresses.

mod common;

use common::{
    fields, model, number, numbers, optional_model, optional_number, sweep_raised, weather_value,
};
use eos_heatpump::error::Error as HeatPumpError;
use eos_heatpump::heatpump::{
    HeatPumpDefrostSettings, HeatPumpOperatingPoint, HeatPumpProfile, WeatherAttributes,
    evaluate_heat_pump, get_heat_pump_operating_points,
};
use eos_parity::{Call, Case, Error, Report, Value as Golden};

fn weather(call: &Call, temp: &str, dew: &str, humidity: &str) -> Result<WeatherAttributes, Error> {
    Ok(WeatherAttributes {
        weather_temp_air: weather_value(call.arg(temp)?)?,
        weather_dew_point: weather_value(call.arg(dew)?)?,
        weather_relative_humidity: weather_value(call.arg(humidity)?)?,
    })
}

fn points_golden(points: &[HeatPumpOperatingPoint]) -> Golden {
    Golden::List(points.iter().map(fields).collect())
}

#[test]
fn evaluate() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/maps/evaluate_heat_pump")?.calls {
        let profile: HeatPumpProfile = model(call, "profile")?;
        let defrost: Option<HeatPumpDefrostSettings> = optional_model(call, "defrost")?;
        let result = evaluate_heat_pump(
            &profile,
            &weather(call, "temp_air", "dew_point", "humidity")?,
            number(call.arg("delivery_temperature_c")?)?,
            optional_number(call.arg("thermal_load_w")?)?,
            defrost.as_ref(),
            optional_number(call.arg("source_temperature_c")?)?,
        );
        report.add(common::compare_outcome(call, result, |r| fields(r.value())));
    }
    report.finish();
    Ok(())
}

#[test]
fn evaluate_sweep() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/maps/evaluate_heat_pump_sweep")?.calls {
        let profile: HeatPumpProfile = model(call, "profile")?;
        let defrost: Option<HeatPumpDefrostSettings> = optional_model(call, "defrost")?;
        let temps = call.arg("temps_air")?.as_list()?;
        let dews = call.arg("dew_points")?.as_list()?;
        let humidities = call.arg("humidities")?.as_list()?;
        let deliveries = numbers(call.arg("deliveries_c")?)?;
        let loads = call.arg("thermal_loads_w")?.as_list()?;
        let mut outcomes = Vec::with_capacity(call.sweep_count()?);
        for index in 0..deliveries.len() {
            let weather = WeatherAttributes {
                weather_temp_air: weather_value(&temps[index])?,
                weather_dew_point: weather_value(&dews[index])?,
                weather_relative_humidity: weather_value(&humidities[index])?,
            };
            let result = evaluate_heat_pump(
                &profile,
                &weather,
                deliveries[index],
                optional_number(&loads[index])?,
                defrost.as_ref(),
                None,
            );
            outcomes.push(result.map_or_else(|e| sweep_raised(&e), |r| fields(r.value())));
        }
        report.add(call.compare_result(Golden::List(outcomes)));
    }
    report.finish();
    Ok(())
}

#[test]
fn operating_points() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/maps/get_heat_pump_operating_points")?.calls {
        let profile: HeatPumpProfile = model(call, "profile")?;
        let weather = WeatherAttributes {
            weather_temp_air: weather_value(call.arg("temp_air")?)?,
            ..WeatherAttributes::default()
        };
        let result = get_heat_pump_operating_points(
            &profile,
            &weather,
            number(call.arg("delivery_temperature_c")?)?,
            optional_number(call.arg("source_temperature_c")?)?,
        );
        if common::skip_set_table(call, &result) {
            continue;
        }
        report.add(common::compare_outcome(call, result, |points| {
            points_golden(&points)
        }));
    }
    report.finish();
    Ok(())
}

#[test]
fn operating_points_sweep() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/maps/get_heat_pump_operating_points_sweep")?.calls {
        let profile: HeatPumpProfile = model(call, "profile")?;
        let temps = call.arg("temps_air")?.as_list()?;
        let deliveries = numbers(call.arg("deliveries_c")?)?;
        let mut outcomes = Vec::with_capacity(call.sweep_count()?);
        for (temp, delivery) in temps.iter().zip(&deliveries) {
            let weather = WeatherAttributes {
                weather_temp_air: weather_value(temp)?,
                ..WeatherAttributes::default()
            };
            let result = get_heat_pump_operating_points(&profile, &weather, *delivery, None);
            outcomes.push(result.map_or_else(|e| sweep_raised(&e), |p| points_golden(&p)));
        }
        report.add(call.compare_result(Golden::List(outcomes)));
    }
    report.finish();
    Ok(())
}

/// A NaN in a set together with numbers: where `sorted` puts it follows the NaN's hash, its
/// address. Where two orders of the set give different results (Python returns either, seen
/// by running it), and where a set is too large to try every order, the port refuses the
/// input (not recorded) with `Unported`.
#[test]
fn address_dependent_inputs_are_refused() -> Result<(), Error> {
    let case = Case::load("heatpump/maps/get_heat_pump_operating_points")?;
    let call = case
        .calls
        .iter()
        .find(|call| call.label == "between sources")
        .expect("the call between sources");
    let grid: HeatPumpProfile = model(call, "profile")?;
    let point = |outdoor: f64, sink: f64, heat: f64| HeatPumpOperatingPoint {
        outdoor_temperature_c: outdoor,
        delivery_temperature_c: sink,
        thermal_power_w: heat,
        electric_power_w: 300.0,
        point_id: "p".to_owned(),
        source: "s".to_owned(),
        quality_flags: Vec::new(),
    };
    let weather = WeatherAttributes::default();
    let sinks: Vec<HeatPumpOperatingPoint> = (0..7)
        .map(|sink| point(5.0, 30.0 + f64::from(sink), 1.0))
        .chain([point(5.0, f64::NAN, 1.0)])
        .collect();
    let inputs = [
        // A NaN sink among numbers: one point, or none.
        (
            vec![
                point(5.0, 35.0, 1.0),
                point(5.0, 45.0, 1.0),
                point(5.0, f64::NAN, 1.0),
            ],
            40.0,
        ),
        // A NaN source among numbers: none, or an `IndexError`.
        (
            vec![point(f64::NAN, 35.0, 1.0), point(10.0, 35.0, 1.0)],
            35.0,
        ),
        // A NaN source after two numbers: one point, or an `IndexError`.
        (
            vec![
                point(0.0, 35.0, 1.0),
                point(10.0, 35.0, 1.0),
                point(f64::NAN, 35.0, 1.0),
            ],
            35.0,
        ),
        // A NaN lower load bound and the number 800 as the upper: the set {NaN, 800} gives
        // one `ValidationError` (800 first) or `ZeroDivisionError` (the NaN first, at the
        // single-point 10 °C corner). With the default allocator CPython put 800 first every
        // time; with `PYTHONMALLOC=malloc` the NaN can take slot 0 and come first.
        (
            vec![
                point(0.0, 35.0, f64::NAN),
                point(0.0, 35.0, 900.0),
                point(10.0, 35.0, 800.0),
            ],
            35.0,
        ),
        // Eight sinks with a NaN: more orders than the port tries.
        (sinks, 40.5),
    ];
    for (points, delivery) in inputs {
        let profile = HeatPumpProfile {
            operating_points: points,
            ..grid.clone()
        };
        let result = get_heat_pump_operating_points(&profile, &weather, delivery, Some(5.0));
        assert!(
            matches!(result, Err(HeatPumpError::Unported(_))),
            "{result:?}"
        );
    }
    Ok(())
}
