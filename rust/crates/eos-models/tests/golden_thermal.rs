//! Replays the golden cases of `akkudoktoreos.devices.models.thermal`.

mod common;

use common::{
    bools, compare_outcome, shaped, thermal_args, thermal_data, thermal_data_value, thermal_params,
    thermal_value,
};
use eos_models::thermal::{self, ThermalParams};
use eos_numeric::{NdArray, View2};
use eos_parity::{Call, Case, Error, Report, Value};

/// Returns the float argument of a call.
fn float(call: &Call, name: &str) -> Result<f64, Error> {
    call.arg(name)?.as_f64()
}

/// Returns the float array argument of a call as it was before the call.
fn array(call: &Call, name: &str) -> Result<NdArray<f64>, Error> {
    call.arg(name)?.to_ndarray_f64()
}

/// Returns the one-dimensional float array argument of a call.
fn floats(call: &Call, name: &str) -> Result<Vec<f64>, Error> {
    call.arg(name)?.to_f64s()
}

/// Returns the index argument of a call.
fn index(call: &Call, name: &str) -> Result<usize, Error> {
    call.arg(name)?.as_usize()
}

/// Returns the array of indices of a call.
fn indices(call: &Call, name: &str) -> Result<Vec<usize>, Error> {
    Ok(call
        .arg(name)?
        .to_i64s()?
        .into_iter()
        .map(|value| usize::try_from(value).expect("an index"))
        .collect())
}

/// Returns the recorded pair `(energy, supported)`.
fn energy_pair((energy, supported): (f64, bool)) -> Value {
    Value::list([Value::from(energy), Value::from(supported)])
}

/// Replays every call of a case with a function that gives the comparison of one call.
fn replay(
    name: &str,
    compare: impl Fn(&Call, &mut Report) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        compare(call, &mut report)?;
    }
    report.finish();
    Ok(())
}

#[test]
fn thermal_params_validates_like_post_init() -> Result<(), Error> {
    replay("models/thermal/thermal_params", |call, report| {
        let actual = ThermalParams::new(thermal_args(call.arg("arguments")?)?)
            .map(|unit| thermal_value(&unit));
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn views() -> Result<(), Error> {
    replay("models/thermal/views", |call, report| {
        let unit = thermal_params(call.arg("unit")?)?;
        let ranges = (0..unit.slots()).map(|slot| match unit.heat_range_w(slot) {
            Some((first, last)) => Value::list([first, last]),
            None => Value::Null,
        });
        let int = |value: usize| Value::from(i64::try_from(value).expect("a small number"));
        let actual = Value::map([
            ("states", int(unit.states())),
            ("tiered", Value::from(unit.tiered())),
            ("slots", int(unit.slots())),
            ("heat_limit_w", Value::from(unit.heat_limit_w())),
            ("arrays", thermal_data_value(&unit.arrays())),
            ("heat_range_w", Value::list(ranges)),
        ]);
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn unsupported_heat_each() -> Result<(), Error> {
    replay("models/thermal/unsupported_heat_each", |call, report| {
        let unit = thermal_params(call.arg("unit")?)?;
        let plans = array(call, "heat_w")?;
        let view = View2::of(&plans);
        let flags: Vec<bool> = (0..view.rows())
            .flat_map(|row| unit.unsupported_heat(view.row(row)))
            .collect();
        report.add(call.compare_result(bools(plans.shape(), &flags)));
        Ok(())
    })
}

#[test]
fn defrost_at() -> Result<(), Error> {
    replay("models/thermal/defrost_at", |call, report| {
        let unit = thermal_params(call.arg("unit")?)?;
        let actual = unit
            .defrost_at(index(call, "slot")?, float(call, "heat_w")?)
            .map(|defrost| match defrost {
                Some((rate, extra, probability)) => Value::list([rate, extra, probability]),
                None => Value::Null,
            });
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

#[test]
fn defrost_at_each() -> Result<(), Error> {
    replay("models/thermal/defrost_at_each", |call, report| {
        let unit = thermal_params(call.arg("unit")?)?;
        let slots = indices(call, "slot")?;
        let heats = floats(call, "heat_w")?;
        let mut flat = Vec::new();
        for (&slot, &heat) in slots.iter().zip(&heats) {
            let (rate, extra, probability) = unit
                .defrost_at(slot, heat)
                .expect("no overflow in this case")
                .expect("the device has rates");
            flat.extend([rate, extra, probability]);
        }
        report.add(call.compare_result(shaped(&[slots.len(), 3], &flat)));
        Ok(())
    })
}

#[test]
fn base_electric_w() -> Result<(), Error> {
    replay("models/thermal/base_electric_w", |call, report| {
        let actual = thermal::base_electric_w(
            &array(call, "op_heat")?,
            &array(call, "op_electric")?,
            &call.arg("op_count")?.to_i64s()?,
            index(call, "slot")?,
            float(call, "heat_w")?,
        );
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn base_electric_w_each() -> Result<(), Error> {
    replay("models/thermal/base_electric_w_each", |call, report| {
        let op_heat = array(call, "op_heat")?;
        let op_electric = array(call, "op_electric")?;
        let op_count = call.arg("op_count")?.to_i64s()?;
        let actual: Vec<f64> = indices(call, "slot")?
            .into_iter()
            .zip(floats(call, "heat_w")?)
            .map(|(slot, heat)| {
                thermal::base_electric_w(&op_heat, &op_electric, &op_count, slot, heat)
            })
            .collect();
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn heat_share() -> Result<(), Error> {
    replay("models/thermal/heat_share", |call, report| {
        let data = thermal_data(call.arg("data")?)?;
        let actual =
            thermal::heat_share(&data.arrays(), index(call, "slot")?, float(call, "heat_w")?);
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn heat_share_each() -> Result<(), Error> {
    replay("models/thermal/heat_share_each", |call, report| {
        let data = thermal_data(call.arg("data")?)?;
        let actual: Vec<f64> = indices(call, "slot")?
            .into_iter()
            .zip(floats(call, "heat_w")?)
            .map(|(slot, heat)| thermal::heat_share(&data.arrays(), slot, heat))
            .collect();
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn thermal_electric_wh() -> Result<(), Error> {
    replay("models/thermal/thermal_electric_wh", |call, report| {
        let data = thermal_data(call.arg("data")?)?;
        let actual = thermal::thermal_electric_wh(
            &data.arrays(),
            index(call, "slot")?,
            float(call, "heat_w")?,
            float(call, "previous_share")?,
        );
        report.add(call.compare_result(energy_pair(actual)));
        Ok(())
    })
}

#[test]
fn thermal_electric_wh_each() -> Result<(), Error> {
    replay("models/thermal/thermal_electric_wh_each", |call, report| {
        let data = thermal_data(call.arg("data")?)?;
        let slots = indices(call, "slot")?;
        let heats = floats(call, "heat_w")?;
        let previous = floats(call, "previous_share")?;
        let (energies, supports): (Vec<f64>, Vec<bool>) = (0..slots.len())
            .map(|row| {
                thermal::thermal_electric_wh(&data.arrays(), slots[row], heats[row], previous[row])
            })
            .unzip();
        let actual = Value::list([Value::from(energies), bools(&[supports.len()], &supports)]);
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn electric_within_limit() -> Result<(), Error> {
    replay("models/thermal/electric_within_limit", |call, report| {
        let data = thermal_data(call.arg("data")?)?;
        let actual = thermal::electric_within_limit(
            &data.arrays(),
            index(call, "slot")?,
            float(call, "heat_w")?,
            float(call, "energy_wh")?,
        );
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn electric_within_limit_each() -> Result<(), Error> {
    replay(
        "models/thermal/electric_within_limit_each",
        |call, report| {
            let data = thermal_data(call.arg("data")?)?;
            let slots = indices(call, "slot")?;
            let heats = floats(call, "heat_w")?;
            let energies = floats(call, "energy_wh")?;
            let actual: Vec<bool> = (0..slots.len())
                .map(|row| {
                    thermal::electric_within_limit(
                        &data.arrays(),
                        slots[row],
                        heats[row],
                        energies[row],
                    )
                })
                .collect();
            report.add(call.compare_result(bools(&[actual.len()], &actual)));
            Ok(())
        },
    )
}

#[test]
fn thermal_step() -> Result<(), Error> {
    replay("models/thermal/thermal_step", |call, report| {
        let data = thermal_data(call.arg("data")?)?;
        let mut out = floats(call, "out_temperature")?;
        let actual = thermal::thermal_step(
            &data.arrays(),
            index(call, "slot")?,
            &floats(call, "temperature")?,
            float(call, "heat_w")?,
            float(call, "previous_share")?,
            &mut out,
        );
        report.add(call.compare_result(energy_pair(actual)));
        report.add(call.compare_after("out_temperature", out));
        Ok(())
    })
}

#[test]
fn thermal_step_each() -> Result<(), Error> {
    replay("models/thermal/thermal_step_each", |call, report| {
        let data = thermal_data(call.arg("data")?)?;
        let slots = indices(call, "slot")?;
        let temperature = array(call, "temperature")?;
        let rows = View2::of(&temperature);
        let heats = floats(call, "heat_w")?;
        let previous = floats(call, "previous_share")?;
        let mut out = Vec::new();
        let mut energies = Vec::new();
        let mut supports = Vec::new();
        for row in 0..slots.len() {
            let mut next = vec![0.0; rows.columns()];
            let (energy, supported) = thermal::thermal_step(
                &data.arrays(),
                slots[row],
                rows.row(row),
                heats[row],
                previous[row],
                &mut next,
            );
            out.extend(next);
            energies.push(energy);
            supports.push(supported);
        }
        let actual = Value::list([
            shaped(temperature.shape(), &out),
            Value::from(energies),
            bools(&[supports.len()], &supports),
        ]);
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn run_thermal() -> Result<(), Error> {
    replay("models/thermal/run_thermal", |call, report| {
        let data = thermal_data(call.arg("data")?)?;
        let mut temperatures = array(call, "temperatures")?;
        let mut electric_wh = floats(call, "electric_wh")?;
        let mut share = floats(call, "share")?;
        let status = thermal::run_thermal(
            &data.arrays(),
            index(call, "start_slot")?,
            &floats(call, "temperature0")?,
            float(call, "previous_share")?,
            &floats(call, "heat_w")?,
            &mut temperatures,
            &mut electric_wh,
            &mut share,
        );
        report.add(call.compare_result(i64::try_from(status).expect("a slot")));
        report.add(call.compare_after("temperatures", &temperatures));
        report.add(call.compare_after("electric_wh", electric_wh));
        report.add(call.compare_after("share", share));
        Ok(())
    })
}

#[test]
fn comfort_hours() -> Result<(), Error> {
    replay("models/thermal/comfort_hours", |call, report| {
        let mut out = floats(call, "out")?;
        thermal::comfort_hours(
            &array(call, "temperatures")?,
            index(call, "start_slot")?,
            &floats(call, "comfort_min")?,
            &floats(call, "comfort_max")?,
            &floats(call, "protection_min")?,
            &floats(call, "hours")?,
            &array(call, "under_weight")?,
            &mut out,
        );
        report.add(call.compare_result(Value::Null));
        report.add(call.compare_after("out", out));
        Ok(())
    })
}

#[test]
fn fit_electric_limit() -> Result<(), Error> {
    replay("models/thermal/fit_electric_limit", |call, report| {
        let unit = thermal_params(call.arg("unit")?)?;
        let actual = thermal::fit_electric_limit(
            &unit,
            index(call, "slot")?,
            float(call, "heat_w")?,
            float(call, "previous_share")?,
            float(call, "electric_budget_wh")?,
        );
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn fit_electric_limit_each() -> Result<(), Error> {
    replay("models/thermal/fit_electric_limit_each", |call, report| {
        let unit = thermal_params(call.arg("unit")?)?;
        let slots = indices(call, "slot")?;
        let heats = floats(call, "heat_w")?;
        let previous = floats(call, "previous_share")?;
        let budgets = floats(call, "electric_budget_wh")?;
        let actual: Vec<f64> = (0..slots.len())
            .map(|row| {
                thermal::fit_electric_limit(
                    &unit,
                    slots[row],
                    heats[row],
                    previous[row],
                    budgets[row],
                )
            })
            .collect();
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn clip_heat_plan() -> Result<(), Error> {
    replay("models/thermal/clip_heat_plan", |call, report| {
        let unit = thermal_params(call.arg("unit")?)?;
        let actual = thermal::clip_heat_plan(&unit, &floats(call, "heat_w")?);
        report.add(call.compare_result(actual));
        Ok(())
    })
}

#[test]
fn clip_heat_plan_each() -> Result<(), Error> {
    replay("models/thermal/clip_heat_plan_each", |call, report| {
        let unit = thermal_params(call.arg("unit")?)?;
        let plans = array(call, "heat_w")?;
        let view = View2::of(&plans);
        let flat: Vec<f64> = (0..view.rows())
            .flat_map(|row| thermal::clip_heat_plan(&unit, view.row(row)))
            .collect();
        report.add(call.compare_result(shaped(plans.shape(), &flat)));
        Ok(())
    })
}
