//! Replays `parity/golden/heatpump/functions`: the curve, electricity, dew-point and frost
//! functions of `devices/heatpump.py`.

mod common;

use common::{
    compare_outcome, encode, fields, model, number, numbers, sweep_raised as raised, weather_value,
};
use eos_heatpump::error::Error as HeatPumpError;
use eos_heatpump::heatpump::{
    FromInstance, HeatPumpDefrostSettings, HeatPumpElectricalSettings, HeatPumpPerformance,
    HeatPumpProfile, Validated, WaterHeatingCurve, WeatherAttributes, calculate_dew_point,
    describe_rated_temperatures, evaluate_heat_pump_electricity, evaluate_water_heating_curve,
    frost_defrost_rate_per_hour, frost_energy_per_defrost_kwh, frost_physics_skip_flag,
    outside_operating_range,
};
use eos_parity::{Case, Error, Report, Value as Golden};

/// `WeatherDataRecord(weather_temp_air=value)`.
fn weather(golden: &Golden) -> Result<WeatherAttributes, Error> {
    Ok(WeatherAttributes {
        weather_temp_air: weather_value(golden)?,
        ..WeatherAttributes::default()
    })
}

fn instance<T: FromInstance>(result: Validated<T>) -> Golden {
    encode(result.instance())
}

/// `_outcome` of a sweep: the field values of the result model, or the raise.
fn outcome<T: FromInstance>(result: Result<Validated<T>, HeatPumpError>) -> Golden {
    result.map_or_else(|error| raised(&error), |result| fields(result.value()))
}

fn float_outcome(result: Result<f64, HeatPumpError>) -> Golden {
    result.map_or_else(|error| raised(&error), Golden::Float)
}

#[test]
fn water_heating_curve() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/functions/evaluate_water_heating_curve")?.calls {
        let curve: WaterHeatingCurve = model(call, "curve")?;
        let result = evaluate_water_heating_curve(
            &curve,
            &weather(call.arg("temp_air")?)?,
            number(call.arg("room_target_c")?)?,
        );
        report.add(compare_outcome(call, result, instance));
    }
    report.finish();
    Ok(())
}

#[test]
fn water_heating_curve_sweep() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/functions/evaluate_water_heating_curve_sweep")?.calls {
        let curve: WaterHeatingCurve = model(call, "curve")?;
        let temps = call.arg("temps_air")?.as_list()?;
        let targets = numbers(call.arg("room_targets_c")?)?;
        let mut outcomes = Vec::with_capacity(call.sweep_count()?);
        for (temp, target) in temps.iter().zip(&targets) {
            outcomes.push(outcome(evaluate_water_heating_curve(
                &curve,
                &weather(temp)?,
                *target,
            )));
        }
        report.add(call.compare_result(Golden::List(outcomes)));
    }
    report.finish();
    Ok(())
}

#[test]
fn heat_pump_electricity() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/functions/evaluate_heat_pump_electricity")?.calls {
        let performance: HeatPumpPerformance = model(call, "performance")?;
        let settings: HeatPumpElectricalSettings = model(call, "settings")?;
        let result = evaluate_heat_pump_electricity(
            &performance,
            number(call.arg("thermal_power_w")?)?,
            number(call.arg("duration_seconds")?)?,
            call.arg("running")?.as_bool()?,
            call.arg("was_running")?.as_bool()?,
            &settings,
        );
        report.add(compare_outcome(call, result, instance));
    }
    report.finish();
    Ok(())
}

#[test]
fn heat_pump_electricity_sweep() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/functions/evaluate_heat_pump_electricity_sweep")?.calls {
        let performance: HeatPumpPerformance = model(call, "performance")?;
        let settings: HeatPumpElectricalSettings = model(call, "settings")?;
        let powers = numbers(call.arg("thermal_powers_w")?)?;
        let durations = numbers(call.arg("durations_seconds")?)?;
        let runnings = call.arg("runnings")?.as_list()?;
        let were = call.arg("were_running")?.as_list()?;
        let mut outcomes = Vec::with_capacity(call.sweep_count()?);
        for index in 0..powers.len() {
            outcomes.push(outcome(evaluate_heat_pump_electricity(
                &performance,
                powers[index],
                durations[index],
                runnings[index].as_bool()?,
                were[index].as_bool()?,
                &settings,
            )));
        }
        report.add(call.compare_result(Golden::List(outcomes)));
    }
    report.finish();
    Ok(())
}

#[test]
fn dew_point_sweep() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/functions/calculate_dew_point_sweep")?.calls {
        let temperatures = numbers(call.arg("temperatures_c")?)?;
        let humidities = numbers(call.arg("relative_humidities")?)?;
        let mut outcomes = Vec::with_capacity(call.sweep_count()?);
        for (temperature, humidity) in temperatures.iter().zip(&humidities) {
            outcomes.push(float_outcome(calculate_dew_point(*temperature, *humidity)));
        }
        report.add(call.compare_result(Golden::List(outcomes)));
    }
    report.finish();
    Ok(())
}

#[test]
fn defrost_rate_sweep() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/functions/frost_defrost_rate_per_hour_sweep")?.calls {
        let settings: HeatPumpDefrostSettings = model(call, "settings")?;
        let outdoors = numbers(call.arg("outdoors_c")?)?;
        let humidities = numbers(call.arg("relative_humidities")?)?;
        let mut outcomes = Vec::with_capacity(call.sweep_count()?);
        for (outdoor, humidity) in outdoors.iter().zip(&humidities) {
            outcomes.push(float_outcome(frost_defrost_rate_per_hour(
                *outdoor, *humidity, &settings,
            )));
        }
        report.add(call.compare_result(Golden::List(outcomes)));
    }
    report.finish();
    Ok(())
}

#[test]
fn energy_per_defrost() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/functions/frost_energy_per_defrost_kwh")?.calls {
        let profile: HeatPumpProfile = model(call, "profile")?;
        let settings: HeatPumpDefrostSettings = model(call, "settings")?;
        let result = frost_energy_per_defrost_kwh(&profile, &settings);
        report.add(compare_outcome(call, result, Golden::Float));
    }
    report.finish();
    Ok(())
}

#[test]
fn physics_skip_flag() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/functions/frost_physics_skip_flag")?.calls {
        let profile: HeatPumpProfile = model(call, "profile")?;
        let settings: HeatPumpDefrostSettings = model(call, "settings")?;
        let flag = frost_physics_skip_flag(
            &profile,
            &settings,
            call.arg("humidity_available")?.as_bool()?,
        );
        report.add(call.compare_result(flag.map_or(Golden::Null, |f| Golden::Str(f.to_owned()))));
    }
    report.finish();
    Ok(())
}

#[test]
fn operating_range() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/functions/outside_operating_range")?.calls {
        let profile: HeatPumpProfile = model(call, "profile")?;
        let temperature = number(call.arg("source_temperature_c")?)?;
        report.add(call.compare_result(outside_operating_range(&profile, temperature)));
    }
    report.finish();
    Ok(())
}

#[test]
fn rated_temperatures() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/functions/describe_rated_temperatures")?.calls {
        let profile: HeatPumpProfile = model(call, "profile")?;
        report.add(call.compare_result(describe_rated_temperatures(&profile).as_str()));
    }
    report.finish();
    Ok(())
}
