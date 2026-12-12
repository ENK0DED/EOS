//! Replays the golden cases of `parity/targets/thermaldistributionlearning.py`.

mod common;
mod support;

use eos_parity::{Case, Error, Report, Value as Golden};
use eos_thermal::thermaldistributionlearning::{
    DEFAULT_MAXIMUM_STEPS, EmitterParameters, estimate_emitter_temperature,
};
use support::{datetime, number, samples, setup};

/// The parameters of a call, `None` where one is a bool or a float count, which the typed
/// Rust parameters cannot hold.
fn parameters(golden: &Golden) -> Result<Option<EmitterParameters>, Error> {
    let map = golden.as_map()?;
    let float = |name: &str| -> Result<Option<f64>, Error> {
        Ok(number(map.get(name).ok_or_else(|| setup(name))?))
    };
    let int = |name: &str| -> Result<Option<i64>, Error> {
        Ok(match map.get(name) {
            Some(Golden::Int(n)) => Some(*n),
            None if name == "maximum_steps" => Some(DEFAULT_MAXIMUM_STEPS),
            _ => None,
        })
    };
    let (
        Some(capacity_j_per_k),
        Some(water_conductance_w_per_k),
        Some(room_conductance_w_per_k),
        Some(minimum_temperature_c),
        Some(maximum_temperature_c),
        Some(maximum_initial_uncertainty_c),
        Some(minimum_history_hours),
        Some(max_age_seconds),
        Some(maximum_steps),
    ) = (
        float("capacity_j_per_k")?,
        float("water_conductance_w_per_k")?,
        float("room_conductance_w_per_k")?,
        float("minimum_temperature_c")?,
        float("maximum_temperature_c")?,
        float("maximum_initial_uncertainty_c")?,
        float("minimum_history_hours")?,
        int("max_age_seconds")?,
        int("maximum_steps")?,
    )
    else {
        return Ok(None);
    };
    Ok(Some(EmitterParameters {
        capacity_j_per_k,
        water_conductance_w_per_k,
        room_conductance_w_per_k,
        minimum_temperature_c,
        maximum_temperature_c,
        maximum_initial_uncertainty_c,
        max_age_seconds,
        minimum_history_hours,
        maximum_steps,
    }))
}

#[test]
fn emitter_estimates() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermaldistributionlearning/estimate_emitter_temperature")?.calls {
        let Some(parameters) = parameters(call.arg("parameters")?)? else {
            call.skip("the typed parameters hold no bool and no float step count");
            continue;
        };
        let room = samples(call.arg("room")?)?;
        let water = samples(call.arg("water")?)?;
        let now = datetime(call.arg("now")?)?;
        let outcome = match estimate_emitter_temperature(&room, &water, &now, &parameters) {
            Ok(estimate) => {
                Ok(common::instance_outcome(&estimate).map_err(|e| setup(format!("{e:?}")))?)
            }
            Err(error) => Err(error),
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}
