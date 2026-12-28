//! Replays the golden cases of `akkudoktoreos.devices.models.inverter`.

mod common;

use common::{compare_outcome, each, owned_values, two_to};
use eos_models::inverter::{self, CurveValue, InverterParams};
use eos_numeric::NdArray;
use eos_parity::{Call, Case, Error, Report, Value};

/// Returns the curve of a recorded dataclass field: a list of points or `None`.
fn curve(value: &Value) -> Result<Option<Vec<(f64, f64)>>, Error> {
    if value.is_null() {
        return Ok(None);
    }
    let mut points = Vec::new();
    for point in value.as_list()? {
        let point = point.as_list()?;
        points.push((point[0].as_f64()?, point[1].as_f64()?));
    }
    Ok(Some(points))
}

/// Returns the parameters of a recorded `InverterParams`.
fn params(value: &Value) -> Result<InverterParams, Error> {
    Ok(InverterParams {
        max_power_w: value.get("max_power_w")?.as_f64()?,
        battery_index: value.get("battery_index")?.as_optional_usize()?,
        dc_to_ac_efficiency: value.get("dc_to_ac_efficiency")?.as_f64()?,
        ac_to_dc_efficiency: value.get("ac_to_dc_efficiency")?.as_f64()?,
        dc_to_ac_efficiency_curve: curve(value.get("dc_to_ac_efficiency_curve")?)?,
        ac_to_dc_efficiency_curve: curve(value.get("ac_to_dc_efficiency_curve")?)?,
        max_ac_charge_power_w: value.get("max_ac_charge_power_w")?.as_optional_f64()?,
        ac_charge_limits_total_charge: value.get("ac_charge_limits_total_charge")?.as_bool()?,
        dc_to_ac_efficiency_reference_load_fraction: value
            .get("dc_to_ac_efficiency_reference_load_fraction")?
            .as_f64()?,
        standby_power_w: value.get("standby_power_w")?.as_f64()?,
    })
}

/// Returns the float argument of a call.
fn float(call: &Call, name: &str) -> Result<f64, Error> {
    call.arg(name)?.as_f64()
}

#[test]
fn the_defaults_are_those_of_the_python_dataclass() -> Result<(), Error> {
    // The call packs `InverterParams(max_power_w=100.0)`: every other field is a default.
    let case = Case::inspect("models/inverter/pack_inverters")?;
    let call = case
        .calls
        .iter()
        .find(|call| call.label == "inverter with defaults")
        .expect("the call");
    let recorded = call.arg("inverters")?.as_list()?;
    assert_eq!(recorded.len(), 1);
    assert_eq!(params(&recorded[0])?, InverterParams::new(100.0));
    Ok(())
}

#[test]
fn pack_inverters() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/pack_inverters")?.calls {
        let inverters: Vec<InverterParams> = call
            .arg("inverters")?
            .as_list()?
            .iter()
            .map(params)
            .collect::<Result<_, _>>()?;
        let actual = inverter::pack_inverters(&inverters)
            .map(|packed| Value::list([&packed.fields, &packed.curve_x, &packed.curve_y]));
        report.add(compare_outcome(call, actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn reference_dc_to_ac_efficiency() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/reference_dc_to_ac_efficiency")?.calls {
        let inverter = params(call.arg("inverter")?)?;
        let actual =
            inverter::reference_dc_to_ac_efficiency(&inverter, float(call, "slot_duration_h")?);
        report.add(compare_outcome(call, actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn interpolate_curve_points() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/interpolate_curve_points")?.calls {
        // A point of a wide curve is a view of the curve in the reference.
        owned_values(call);
        let actual = inverter::interpolate_curve_points(
            &call.arg("curve_x")?.to_ndarray_f64()?,
            &call.arg("curve_y")?.to_ndarray_f64()?,
            call.arg("inverter")?.as_usize()?,
            call.arg("kind")?.as_usize()?,
            call.arg("points")?.as_usize()?,
            float(call, "load_fraction")?,
        );
        report.add(compare_outcome(call, actual.map(curve_value)));
    }
    report.finish();
    Ok(())
}

/// Efficiencies as compiled code makes them: without elements, of shapes numpy has no
/// array of. The recorder makes them inside compiled code and records the shape of the
/// result; nothing here takes memory by the size of a dimension.
#[test]
fn interpolate_curve_points_compiled() -> Result<(), Error> {
    let mut report = Report::new();
    let curve_x = NdArray::from_vec(&[1, 1, 2], vec![0.0, 1.0]).expect("two load fractions");
    for call in &Case::load("models/inverter/interpolate_curve_points_compiled")?.calls {
        let shape: Vec<usize> = call
            .arg("shape")?
            .as_list()?
            .iter()
            .map(Value::as_usize)
            .collect::<Result<_, _>>()?;
        let curve_y = NdArray::try_filled_compiled(&shape, 0.0).expect("an array of numba");
        let actual = inverter::interpolate_curve_points(
            &curve_x,
            &curve_y,
            0,
            0,
            call.arg("points")?.as_usize()?,
            float(call, "load_fraction")?,
        );
        report.add(compare_outcome(
            call,
            actual.map(|value| match value {
                CurveValue::Array(efficiencies) => {
                    assert!(efficiencies.is_empty(), "{}", call.place());
                    Value::list(efficiencies.shape().iter().map(|&length| {
                        Value::from(i64::try_from(length).expect("a length of 63 bits"))
                    }))
                }
                CurveValue::Float(_) => panic!("{}: a number", call.place()),
            }),
        ));
    }
    report.finish();
    Ok(())
}

/// Returns what `interpolate_curve_points` returned as the recorder writes it: a float,
/// or the array of a `curve_y` of more than three dimensions.
fn curve_value(value: CurveValue) -> Value {
    match value {
        CurveValue::Float(efficiency) => Value::from(efficiency),
        CurveValue::Array(efficiencies) => Value::from(&efficiencies),
    }
}

#[test]
fn dc_to_ac_efficiency_at() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/dc_to_ac_efficiency_at")?.calls {
        let actual = inverter::dc_to_ac_efficiency_at(
            &call.arg("fields")?.to_ndarray_f64()?,
            &call.arg("curve_x")?.to_ndarray_f64()?,
            &call.arg("curve_y")?.to_ndarray_f64()?,
            call.arg("inverter")?.as_usize()?,
            float(call, "ac_wh")?,
            float(call, "slot_duration_h")?,
            float(call, "scale")?,
        );
        report.add(compare_outcome(call, actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn ac_charge_factor() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/ac_charge_factor")?.calls {
        let actual = inverter::ac_charge_factor(
            &call.arg("fields")?.to_ndarray_f64()?,
            float(call, "max_charge_w")?,
            call.arg("inverter")?.as_usize()?,
            float(call, "factor")?,
        );
        report.add(compare_outcome(call, actual));
    }
    report.finish();
    Ok(())
}

/// An inverter of 2**63, with fields of the dimensions of the reference (the conversion
/// of the int fails) and of others (the compilation fails, which comes first).
#[test]
fn ac_charge_factor_inverter() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/ac_charge_factor_inverter")?.calls {
        let actual = inverter::ac_charge_factor(
            &call.arg("fields")?.to_ndarray_f64()?,
            float(call, "max_charge_w")?,
            two_to(call.arg("power")?, 0)?,
            float(call, "factor")?,
        );
        report.add(compare_outcome(call, actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn solve_ac_for_dc_energy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/solve_ac_for_dc_energy")?.calls {
        let actual = inverter::solve_ac_for_dc_energy(
            &call.arg("curve_x")?.to_ndarray_f64()?,
            &call.arg("curve_y")?.to_ndarray_f64()?,
            call.arg("inverter")?.as_usize()?,
            call.arg("points")?.as_usize()?,
            float(call, "dc_wh")?,
            float(call, "rated_wh")?,
            float(call, "upper_ac_wh")?,
        );
        report.add(compare_outcome(call, actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn solve_ac_for_charge_dc_energy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/solve_ac_for_charge_dc_energy")?.calls {
        let actual = inverter::solve_ac_for_charge_dc_energy(
            &call.arg("curve_x")?.to_ndarray_f64()?,
            &call.arg("curve_y")?.to_ndarray_f64()?,
            call.arg("inverter")?.as_usize()?,
            call.arg("points")?.as_usize()?,
            float(call, "dc_wh")?,
            float(call, "rated_wh")?,
        );
        report.add(compare_outcome(call, actual));
    }
    report.finish();
    Ok(())
}

/// Returns the elements of the float array argument of a call.
fn floats(call: &Call, name: &str) -> Result<Vec<f64>, Error> {
    call.arg(name)?.to_f64s()
}

// The `*_each` cases are sweeps: the function is called once per element of arrays of
// random inputs. `sweep_count` is the recorded number of elements; the loader checked that
// every swept argument and the result have that length.

#[test]
fn interpolate_curve_points_each() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/interpolate_curve_points_each")?.calls {
        let curve_x = call.arg("curve_x")?.to_ndarray_f64()?;
        let curve_y = call.arg("curve_y")?.to_ndarray_f64()?;
        let inverter = call.arg("inverter")?.as_usize()?;
        let kind = call.arg("kind")?.as_usize()?;
        let points = call.arg("points")?.as_usize()?;
        let load_fraction = floats(call, "load_fraction")?;
        let actual = each((0..call.sweep_count()?).map(|element| {
            // The curves of these cases have three dimensions.
            inverter::curve_efficiency_at(
                &curve_x,
                &curve_y,
                inverter,
                kind,
                points,
                load_fraction[element],
            )
        }));
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn dc_to_ac_efficiency_at_each() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/dc_to_ac_efficiency_at_each")?.calls {
        let fields = call.arg("fields")?.to_ndarray_f64()?;
        let curve_x = call.arg("curve_x")?.to_ndarray_f64()?;
        let curve_y = call.arg("curve_y")?.to_ndarray_f64()?;
        let inverter = call.arg("inverter")?.as_usize()?;
        let (hours, scale) = (float(call, "slot_duration_h")?, float(call, "scale")?);
        let ac_wh = floats(call, "ac_wh")?;
        let actual = each((0..call.sweep_count()?).map(|element| {
            inverter::dc_to_ac_efficiency_at(
                &fields,
                &curve_x,
                &curve_y,
                inverter,
                ac_wh[element],
                hours,
                scale,
            )
        }));
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn ac_charge_factor_each() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/ac_charge_factor_each")?.calls {
        let fields = call.arg("fields")?.to_ndarray_f64()?;
        let inverter = call.arg("inverter")?.as_usize()?;
        let (max_charge_w, factor) = (floats(call, "max_charge_w")?, floats(call, "factor")?);
        let actual = each((0..call.sweep_count()?).map(|element| {
            inverter::ac_charge_factor(&fields, max_charge_w[element], inverter, factor[element])
        }));
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn solve_ac_for_dc_energy_each() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/solve_ac_for_dc_energy_each")?.calls {
        let curve_x = call.arg("curve_x")?.to_ndarray_f64()?;
        let curve_y = call.arg("curve_y")?.to_ndarray_f64()?;
        let inverter = call.arg("inverter")?.as_usize()?;
        let points = call.arg("points")?.as_usize()?;
        let rated_wh = float(call, "rated_wh")?;
        let (dc_wh, upper_ac_wh) = (floats(call, "dc_wh")?, floats(call, "upper_ac_wh")?);
        let actual = each((0..call.sweep_count()?).map(|element| {
            inverter::solve_ac_for_dc_energy(
                &curve_x,
                &curve_y,
                inverter,
                points,
                dc_wh[element],
                rated_wh,
                upper_ac_wh[element],
            )
        }));
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn solve_ac_for_charge_dc_energy_each() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/inverter/solve_ac_for_charge_dc_energy_each")?.calls {
        let curve_x = call.arg("curve_x")?.to_ndarray_f64()?;
        let curve_y = call.arg("curve_y")?.to_ndarray_f64()?;
        let inverter = call.arg("inverter")?.as_usize()?;
        let points = call.arg("points")?.as_usize()?;
        let rated_wh = float(call, "rated_wh")?;
        let dc_wh = floats(call, "dc_wh")?;
        let actual = each((0..call.sweep_count()?).map(|element| {
            inverter::solve_ac_for_charge_dc_energy(
                &curve_x,
                &curve_y,
                inverter,
                points,
                dc_wh[element],
                rated_wh,
            )
        }));
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}
