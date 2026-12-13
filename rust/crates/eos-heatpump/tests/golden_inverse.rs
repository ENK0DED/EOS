//! Replays `parity/golden/heatpump/inverse`: `infer_thermal_power_from_electric` of
//! `devices/heatpump.py`.

mod common;

use common::{fields, model, number, numbers, optional_number, sweep_raised, weather_value};
use eos_heatpump::heatpump::{
    HeatPumpElectricalSettings, HeatPumpProfile, WeatherAttributes,
    infer_thermal_power_from_electric,
};
use eos_parity::{Case, Error, Report, Value as Golden};

fn weather(golden: &Golden) -> Result<WeatherAttributes, Error> {
    Ok(WeatherAttributes {
        weather_temp_air: weather_value(golden)?,
        ..WeatherAttributes::default()
    })
}

#[test]
fn inverse() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/inverse/infer_thermal_power_from_electric")?.calls {
        let profile: HeatPumpProfile = model(call, "profile")?;
        let electrical: HeatPumpElectricalSettings = model(call, "electrical")?;
        let result = infer_thermal_power_from_electric(
            &profile,
            &weather(call.arg("temp_air")?)?,
            number(call.arg("delivery_temperature_c")?)?,
            number(call.arg("electric_power_w")?)?,
            &electrical,
            optional_number(call.arg("source_temperature_c")?)?,
        );
        if common::skip_set_table(call, &result) {
            continue;
        }
        report.add(common::compare_outcome(call, result, |r| fields(r.value())));
    }
    report.finish();
    Ok(())
}

#[test]
fn inverse_sweep() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/inverse/infer_thermal_power_from_electric_sweep")?.calls {
        let profile: HeatPumpProfile = model(call, "profile")?;
        let electrical: HeatPumpElectricalSettings = model(call, "electrical")?;
        let temps = call.arg("temps_air")?.as_list()?;
        let deliveries = numbers(call.arg("deliveries_c")?)?;
        let electric = numbers(call.arg("electric_powers_w")?)?;
        let mut outcomes = Vec::with_capacity(call.sweep_count()?);
        for index in 0..deliveries.len() {
            let result = infer_thermal_power_from_electric(
                &profile,
                &weather(&temps[index])?,
                deliveries[index],
                electric[index],
                &electrical,
                None,
            );
            outcomes.push(result.map_or_else(|e| sweep_raised(&e), |r| fields(r.value())));
        }
        report.add(call.compare_result(Golden::List(outcomes)));
    }
    report.finish();
    Ok(())
}
