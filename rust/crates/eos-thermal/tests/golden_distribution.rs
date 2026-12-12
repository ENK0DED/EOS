//! Replays the golden cases of `parity/targets/thermaldistribution.py`.

mod common;
mod support;

use eos_parity::{Array, Call, Case, Error, Report, Value as Golden};
use eos_thermal::thermaldistribution as td;
use support::{Skips, distribution, flow_or_fan, number, optional, room_model, strs};

/// Replays each call of a case with `replay`, which returns the outcome to compare.
fn replay(
    name: &str,
    replay: impl Fn(&Call) -> Result<Option<Result<Golden, eos_thermal::Error>>, Error>,
) -> Result<(), Error> {
    replay_skipping(name, &Skips::NONE, replay)
}

/// [`replay`], where `replay` gives no outcome for a call whose inputs the typed Rust
/// arguments cannot hold: one of `skips`, or the replay fails.
fn replay_skipping(
    name: &str,
    skips: &Skips<'_>,
    replay: impl Fn(&Call) -> Result<Option<Result<Golden, eos_thermal::Error>>, Error>,
) -> Result<(), Error> {
    let case = Case::load(name)?;
    skips.check(&case)?;
    let mut report = Report::new();
    for call in &case.calls {
        if let Some(outcome) = replay(call)? {
            skips.decoded(call)?;
            report.add(call.compare_outcome(outcome));
        } else {
            skips.skip(call)?;
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn distribution_state_names() -> Result<(), Error> {
    replay("thermaldistribution/distribution_state_names", |call| {
        let d = distribution(call.arg("distribution")?)?;
        Ok(Some(Ok(strs(&td::distribution_state_names(&d)))))
    })
}

#[test]
fn distribution_additional_state_names() -> Result<(), Error> {
    replay(
        "thermaldistribution/distribution_additional_state_names",
        |call| {
            let d = distribution(call.arg("distribution")?)?;
            Ok(Some(Ok(strs(&td::distribution_additional_state_names(&d)))))
        },
    )
}

#[test]
fn distribution_temperature_bounds() -> Result<(), Error> {
    replay(
        "thermaldistribution/distribution_temperature_bounds",
        |call| {
            let d = distribution(call.arg("distribution")?)?;
            let bounds = td::distribution_temperature_bounds(&d)
                .into_iter()
                .map(|(low, high)| Golden::List(vec![Golden::Float(low), Golden::Float(high)]))
                .collect();
            Ok(Some(Ok(Golden::List(bounds))))
        },
    )
}

#[test]
fn source_temperature_state_index() -> Result<(), Error> {
    replay(
        "thermaldistribution/source_temperature_state_index",
        |call| {
            let d = distribution(call.arg("distribution")?)?;
            let index = td::source_temperature_state_index(&d).map_or(Golden::Null, |i| {
                Golden::Int(i64::try_from(i).unwrap_or(-1))
            });
            Ok(Some(Ok(index)))
        },
    )
}

#[test]
fn source_flow_conductance_w_per_k() -> Result<(), Error> {
    replay(
        "thermaldistribution/source_flow_conductance_w_per_k",
        |call| {
            let d = distribution(call.arg("distribution")?)?;
            let signal = flow_or_fan(call.arg("options")?)?;
            Ok(Some(
                td::source_flow_conductance_w_per_k(&d, &signal).map(optional),
            ))
        },
    )
}

#[test]
fn distribution_electric_power_w() -> Result<(), Error> {
    replay(
        "thermaldistribution/distribution_electric_power_w",
        |call| {
            let d = distribution(call.arg("distribution")?)?;
            let signal = flow_or_fan(call.arg("options")?)?;
            Ok(Some(td::distribution_electric_power_w(&d, &signal).map(
                |(power, flags)| Golden::List(vec![optional(power), strs(&flags)]),
            )))
        },
    )
}

#[test]
fn distribution_quality_flags() -> Result<(), Error> {
    replay("thermaldistribution/distribution_quality_flags", |call| {
        let d = distribution(call.arg("distribution")?)?;
        let signal = flow_or_fan(call.arg("options")?)?;
        Ok(Some(
            td::distribution_quality_flags(&d, &signal).map(|flags| strs(&flags)),
        ))
    })
}

#[test]
fn distribution_capacities_j_per_k() -> Result<(), Error> {
    replay(
        "thermaldistribution/distribution_capacities_j_per_k",
        |call| {
            let building = room_model(call.arg("building")?)?;
            let d = distribution(call.arg("distribution")?)?;
            Ok(Some(
                td::distribution_capacities_j_per_k(&building, &d).map(Golden::from),
            ))
        },
    )
}

#[test]
fn build_distribution_dynamics() -> Result<(), Error> {
    let skips = Skips {
        labels: &["water bool seconds", "water str seconds"],
        reason: "the Rust function takes the duration as an f64",
    };
    replay_skipping(
        "thermaldistribution/build_distribution_dynamics",
        &skips,
        |call| {
            let Some(seconds) = number(call.arg("seconds")?) else {
                return Ok(None);
            };
            let building = room_model(call.arg("building")?)?;
            let d = distribution(call.arg("distribution")?)?;
            let signal = flow_or_fan(call.arg("options")?)?;
            let dynamics = match td::build_distribution_dynamics(&building, &d, seconds, &signal) {
                Ok(dynamics) => dynamics,
                Err(error) => return Ok(Some(Err(error))),
            };
            let recorded = call.result().map(Golden::as_list).transpose()?;
            let n = dynamics.b.len();
            let arrays = [
                Array::from_f64(&[n, n], dynamics.a.as_slice()),
                Array::from_f64(&[n], &dynamics.b),
                Array::from_f64(&[n], &dynamics.e),
            ];
            let results = arrays
                .into_iter()
                .enumerate()
                .map(|(i, array)| {
                    // The reference returns views into the augmented transition matrix.
                    match recorded
                        .and_then(|items| items.get(i))
                        .map(Golden::as_array)
                    {
                        Some(Ok(view)) => Golden::Array(array.as_recorded(view)),
                        _ => Golden::Array(array),
                    }
                })
                .collect();
            Ok(Some(Ok(Golden::List(results))))
        },
    )
}

/// The temperatures of a call, `None` where one is not a number.
fn temperatures(golden: &Golden) -> Result<Option<Vec<f64>>, Error> {
    Ok(golden.as_list()?.iter().map(number).collect())
}

#[test]
fn step_distribution() -> Result<(), Error> {
    let skips = Skips {
        labels: &["water flow bool power", "water flow str state"],
        reason: "the Rust function takes the temperatures, power and duration as f64",
    };
    replay_skipping("thermaldistribution/step_distribution", &skips, |call| {
        let (Some(states), Some(power), Some(outdoor), Some(seconds)) = (
            temperatures(call.arg("temperatures_c")?)?,
            number(call.arg("thermal_power_w")?),
            number(call.arg("outdoor_temperature_c")?),
            number(call.arg("seconds")?),
        ) else {
            return Ok(None);
        };
        let building = room_model(call.arg("building")?)?;
        let d = distribution(call.arg("distribution")?)?;
        let signal = flow_or_fan(call.arg("options")?)?;
        let result =
            td::step_distribution(&building, &d, &states, power, outdoor, seconds, &signal);
        Ok(Some(match result {
            Ok(value) => {
                Ok(common::instance_outcome(&value)
                    .map_err(|e| support::setup(format!("{e:?}")))?)
            }
            Err(error) => Err(error),
        }))
    })
}

#[test]
fn step_distribution_sweep() -> Result<(), Error> {
    replay("thermaldistribution/step_distribution_sweep", |call| {
        let building = room_model(call.arg("building")?)?;
        let d = distribution(call.arg("distribution")?)?;
        let signal = flow_or_fan(call.arg("options")?)?;
        let states = call.arg("temperatures_c")?.to_ndarray_f64()?;
        let powers = call.arg("thermal_power_w")?.to_f64s()?;
        let outdoor = call.arg("outdoor_temperature_c")?.to_f64s()?;
        let seconds = call.arg("seconds")?.to_f64s()?;
        let width = states.shape()[1];
        let mut results = Vec::new();
        for i in 0..call.sweep_count()? {
            let state = &states.as_slice()[i * width..(i + 1) * width];
            let result = td::step_distribution(
                &building, &d, state, powers[i], outdoor[i], seconds[i], &signal,
            );
            results.push(match result {
                Ok(value) => common::encode(&value),
                Err(error) => support::error_element(&error),
            });
        }
        Ok(Some(Ok(Golden::List(results))))
    })
}
