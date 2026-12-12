//! Replays the golden cases of `parity/targets/thermallearning.py`.

mod common;
mod support;

use eos_parity::{Array, Call, Case, Error, Map, Report, Value as Golden};
use eos_thermal::thermallearning::{self as tl, Diagnostic, StateOptions};
use eos_thermal::thermalmodels::{RoomModel, RoomModelKind};
use support::{
    Skips, datetime, lease, number, optional_samples, py_number, room_model, sample_table, samples,
    setup, times,
};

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
fn measured_samples() -> Result<(), Error> {
    replay("thermallearning/measured_samples", |call| {
        let rows = samples(call.arg("samples")?)?;
        let now = datetime(call.arg("now")?)?;
        Ok(Some(match tl::measured_samples(&rows, &now) {
            Ok(kept) => Ok(sample_table(&kept)?),
            Err(error) => Err(error),
        }))
    })
}

#[test]
fn latest_measurement() -> Result<(), Error> {
    replay("thermallearning/latest_measurement", |call| {
        let rows = samples(call.arg("samples")?)?;
        let now = datetime(call.arg("now")?)?;
        let age = lease(call.arg("maximum_age_seconds")?)?;
        Ok(Some(match tl::latest_measurement(&rows, &now, age) {
            Ok(sample) => Ok(sample_table(&[sample])?),
            Err(error) => Err(error),
        }))
    })
}

#[test]
fn sample_values() -> Result<(), Error> {
    replay("thermallearning/sample_values", |call| {
        let rows = samples(call.arg("samples")?)?;
        let grid = times(call.arg("times")?)?;
        let lease = lease(call.arg("max_age_seconds")?)?;
        Ok(Some(tl::sample_values(&rows, &grid, lease).map(|values| {
            Golden::List(values.into_iter().map(support::optional).collect())
        })))
    })
}

#[test]
fn rc2_transition() -> Result<(), Error> {
    let skips = Skips {
        labels: &["bool"],
        reason: "the Rust function takes the duration as an f64",
    };
    replay_skipping("thermallearning/rc2_transition", &skips, |call| {
        let Some(seconds) = number(call.arg("seconds")?) else {
            return Ok(None);
        };
        let model = room_model(call.arg("model")?)?;
        Ok(Some(tl::rc2_transition(&model, seconds).map(|t| {
            Golden::Array(Array::from_f64(&[4, 4], t.as_slice()))
        })))
    })
}

#[test]
fn rc2_transition_sweep() -> Result<(), Error> {
    replay("thermallearning/rc2_transition_sweep", |call| {
        let kind = match call.arg("model_class")?.as_str()? {
            "ThermalRC2Parameters" => RoomModelKind::Electric,
            _ => RoomModelKind::Building,
        };
        let column = |name: &str| call.arg(name).and_then(Golden::to_f64s);
        let (loss, exchange, ratio, gain, seconds) = (
            column("room_loss_per_hour")?,
            column("room_mass_exchange_per_hour")?,
            column("mass_capacity_ratio")?,
            column("gain_kelvin_per_kwh")?,
            column("seconds")?,
        );
        let count = call.sweep_count()?;
        let mut out = Vec::with_capacity(count * 16);
        for i in 0..count {
            let model = RoomModel {
                kind,
                room_loss_per_hour: loss[i],
                room_mass_exchange_per_hour: exchange[i],
                mass_capacity_ratio: ratio[i],
                gain_kelvin_per_kwh: gain[i],
            };
            match tl::rc2_transition(&model, seconds[i]) {
                Ok(t) => out.extend_from_slice(t.as_slice()),
                Err(error) => return Ok(Some(Err(error))),
            }
        }
        Ok(Some(Ok(Golden::Array(Array::from_f64(
            &[count, 4, 4],
            &out,
        )))))
    })
}

/// The recorded int or float of `options[name]`, if given.
fn py_option(options: &Map, name: &str) -> Result<Option<eos_thermal::Number>, Error> {
    options
        .get(name)
        .map(|value| py_number(value).ok_or_else(|| setup(format!("{name} is not a number"))))
        .transpose()
}

/// The recorded number of `options[name]`, if given.
fn option(options: &Map, name: &str) -> Result<Option<f64>, Error> {
    options
        .get(name)
        .map(|value| number(value).ok_or_else(|| setup(format!("{name} is not a number"))))
        .transpose()
}

fn diagnostics(entries: &tl::Diagnostics) -> Golden {
    Golden::map(entries.iter().map(|(key, value)| {
        let value = match value {
            Diagnostic::Bool(b) => Golden::Bool(*b),
            Diagnostic::Float(x) => Golden::Float(*x),
            Diagnostic::Str(text) => Golden::Str(text.clone()),
        };
        (*key, value)
    }))
}

#[test]
fn estimate_thermal_state() -> Result<(), Error> {
    replay("thermallearning/estimate_thermal_state", |call| {
        let model = room_model(call.arg("model")?)?;
        let room = samples(call.arg("room")?)?;
        let outdoor = samples(call.arg("outdoor")?)?;
        let power = samples(call.arg("power")?)?;
        let now = datetime(call.arg("now")?)?;
        let start = datetime(call.arg("start")?)?;
        let age = lease(call.arg("max_age_seconds")?)?;
        let hours = lease(call.arg("minimum_history_hours")?)?;
        let recorded = call.arg("options")?.as_map()?;
        let history = match recorded.get("model_input_history") {
            Some(table) => optional_samples(table)?,
            None => None,
        };
        let defaults = StateOptions::default();
        let options = StateOptions {
            power_to_model_input: option(recorded, "power_to_model_input")?
                .unwrap_or(defaults.power_to_model_input),
            negative_idle_tolerance_w: py_option(recorded, "negative_idle_tolerance_w")?
                .unwrap_or(defaults.negative_idle_tolerance_w),
            model_input_power_w: py_option(recorded, "model_input_power_w")?,
            model_input_history: history.as_deref(),
            room_observation_window_seconds: option(recorded, "room_observation_window_seconds")?,
            min_model_input_w: py_option(recorded, "min_model_input_w")?
                .unwrap_or(defaults.min_model_input_w),
        };
        let result = tl::estimate_thermal_state(
            &model, &room, &outdoor, &power, &now, &start, age, hours, &options,
        );
        Ok(Some(match result {
            Ok((state, entries)) => Ok(Golden::map([
                (
                    "state",
                    common::instance_outcome(&state).map_err(|e| setup(format!("{e:?}")))?,
                ),
                ("diagnostics", diagnostics(&entries)),
            ])),
            Err(error) => Err(error),
        }))
    })
}

/// An array of a fit with NaN for `None`, as the target passes it.
fn optional_values(golden: &Golden) -> Result<Vec<Option<f64>>, Error> {
    Ok(golden
        .to_f64s()?
        .into_iter()
        .map(|value| (!value.is_nan()).then_some(value))
        .collect())
}

#[test]
fn fit_room_model() -> Result<(), Error> {
    replay("thermallearning/fit_room_model", |call| {
        let grid = times(call.arg("times")?)?;
        let room = optional_values(call.arg("room_c")?)?;
        let outdoor = optional_values(call.arg("outdoor_c")?)?;
        let input = optional_values(call.arg("input_w")?)?;
        let basis = match call.arg("options")?.as_map()?.get("input_basis") {
            Some(basis) => basis.as_str()?.to_owned(),
            None => "electric".to_owned(),
        };
        Ok(Some(
            match tl::fit_room_model(&grid, &room, &outdoor, &input, &basis) {
                Ok(fit) => Ok(common::instance_outcome(&fit).map_err(|e| setup(format!("{e:?}")))?),
                Err(error) => Err(error),
            },
        ))
    })
}

/// The outdoor readings of the prior: an array of float64 (floats) or int64 (ints), or a
/// list of ints and floats.
fn readings(golden: &Golden) -> Result<Vec<eos_thermal::Number>, Error> {
    use eos_pydantic::value::Int;
    match golden {
        Golden::List(items) => items
            .iter()
            .map(|item| py_number(item).ok_or_else(|| setup("a reading is no number")))
            .collect(),
        Golden::Array(array) if array.dtype() == eos_parity::DType::I64 => Ok(golden
            .to_i64s()?
            .into_iter()
            .map(|value| eos_thermal::Number::Int(Int::Small(value)))
            .collect()),
        _ => Ok(golden
            .to_f64s()?
            .into_iter()
            .map(eos_thermal::Number::Float)
            .collect()),
    }
}

#[test]
fn annual_heat_loss_prior() -> Result<(), Error> {
    replay("thermallearning/annual_heat_loss_prior", |call| {
        let (Some(delivered), Some(limit)) = (
            py_number(call.arg("delivered_space_heat_kwh")?),
            py_number(call.arg("heating_limit_c")?),
        ) else {
            return Err(setup("the amount and the limit are numbers"));
        };
        let weather = readings(call.arg("outdoor_temperatures_c")?)?;
        let interval = match call.arg("options")?.as_map()?.get("interval_seconds") {
            Some(interval) => interval.as_i64()?,
            None => 3600,
        };
        Ok(Some(
            tl::annual_heat_loss_prior(&delivered, &weather, &limit, interval).map(Golden::Float),
        ))
    })
}

#[test]
fn annual_heat_loss_prior_sweep() -> Result<(), Error> {
    replay("thermallearning/annual_heat_loss_prior_sweep", |call| {
        let delivered = call.arg("delivered_space_heat_kwh")?.to_f64s()?;
        let limits = call.arg("heating_limit_c")?.to_f64s()?;
        let weather = readings(call.arg("outdoor_temperatures_c")?)?;
        let interval = call.arg("interval_seconds")?.as_i64()?;
        let mut out = Vec::new();
        for i in 0..call.sweep_count()? {
            match tl::annual_heat_loss_prior(
                &delivered[i].into(),
                &weather,
                &limits[i].into(),
                interval,
            ) {
                Ok(value) => out.push(value),
                Err(error) => return Ok(Some(Err(error))),
            }
        }
        Ok(Some(Ok(Golden::from(out))))
    })
}
