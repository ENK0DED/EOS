//! Replays the golden cases of `parity/targets/thermaldistributionlearning.py`.

mod common;
mod support;

use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::value::Int;
use eos_thermal::thermaldistributionlearning::{
    DEFAULT_MAXIMUM_STEPS, EmitterParameters, estimate_emitter_temperature,
};
use eos_thermal::{Number, saturating_i64};
use support::{Skips, datetime, py_int, py_number, samples, setup};

/// The parameters of a call, `None` where one is a bool or the step count a float, which the
/// typed Rust parameters cannot hold.
///
/// # Errors
///
/// A parameter of another form: the replay fails instead of skipping the call.
fn parameters(golden: &Golden) -> Result<Option<EmitterParameters>, Error> {
    let map = golden.as_map()?;
    let get = |name: &str| map.get(name).ok_or_else(|| setup(name));
    // An int or a float, an int beyond 64 bits as its digits; a bool is a case of its own.
    let real = |name: &str| -> Result<Option<Number>, Error> {
        match get(name)? {
            Golden::Bool(_) => Ok(None),
            value @ (Golden::Int(_) | Golden::Float(_) | Golden::Str(_)) => py_number(value)
                .map(Some)
                .ok_or_else(|| setup(format!("{name} is not a number"))),
            _ => Err(setup(format!("{name} is not a number"))),
        }
    };
    let int = |name: &str| -> Result<Option<Int>, Error> {
        match map.get(name) {
            Some(value @ (Golden::Int(_) | Golden::Str(_))) => Ok(Some(py_int(value)?)),
            Some(Golden::Bool(_) | Golden::Float(_)) => Ok(None),
            None if name == "maximum_steps" => Ok(Some(Int::Small(DEFAULT_MAXIMUM_STEPS))),
            _ => Err(setup(format!("{name} is not an int"))),
        }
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
        real("capacity_j_per_k")?,
        real("water_conductance_w_per_k")?,
        real("room_conductance_w_per_k")?,
        real("minimum_temperature_c")?,
        real("maximum_temperature_c")?,
        real("maximum_initial_uncertainty_c")?,
        real("minimum_history_hours")?,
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
        maximum_steps: saturating_i64(&maximum_steps),
    }))
}

/// The calls whose parameters the typed Rust parameters cannot hold.
const SKIPS: Skips<'static> = Skips {
    labels: &["bool conductance", "bool steps", "float steps"],
    reason: "the typed parameters hold no bool and no float step count",
};

#[test]
fn emitter_estimates() -> Result<(), Error> {
    let case = Case::load("thermaldistributionlearning/estimate_emitter_temperature")?;
    SKIPS.check(&case)?;
    let mut report = Report::new();
    for call in &case.calls {
        let Some(parameters) = parameters(call.arg("parameters")?)? else {
            SKIPS.skip(call)?;
            continue;
        };
        SKIPS.decoded(call)?;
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
