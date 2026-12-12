//! Replays the golden cases of `akkudoktoreos.devices.models.appliance`.

mod common;

use common::{compare_outcome, two_to};
use eos_models::appliance::{self, ApplianceParams};
use eos_parity::{Call, Case, Error, Mismatch, Report, Value};

/// Returns the floats of a recorded tuple of floats.
fn floats(value: &Value) -> Result<Vec<f64>, Error> {
    value.as_list()?.iter().map(Value::as_f64).collect()
}

/// Returns the parameters of a recorded `ApplianceParams`.
fn params(value: &Value) -> Result<ApplianceParams, Error> {
    let pinned = value.get("pinned_load_wh")?;
    Ok(ApplianceParams {
        run_energy_wh: floats(value.get("run_energy_wh")?)?,
        pinned_load_wh: if pinned.is_null() {
            None
        } else {
            Some(floats(pinned)?)
        },
    })
}

/// Compares `pack_appliances` for the appliances of a call and a number of slots.
fn compare_packed(call: &Call, slots: usize) -> Result<Result<(), Mismatch>, Error> {
    let appliances: Vec<ApplianceParams> = call
        .arg("appliances")?
        .as_list()?
        .iter()
        .map(params)
        .collect::<Result<_, _>>()?;
    let actual = appliance::pack_appliances(&appliances, slots).map(|packed| {
        Value::list([
            Value::from(&packed.run_energy),
            Value::from(&packed.run_slots),
            Value::from(&packed.pinned),
        ])
    });
    Ok(compare_outcome(call, actual))
}

#[test]
fn pack_appliances() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/appliance/pack_appliances")?.calls {
        report.add(compare_packed(call, call.arg("slots")?.as_usize()?)?);
    }
    report.finish();
    Ok(())
}

/// An appliance and 2^57 slots are valid dimensions of numpy, and a MemoryError on the
/// machine of the golden cases: the port names the array instead of an exception.
#[test]
fn a_pinned_load_of_more_memory_than_the_bound_is_undefined() {
    let one = [ApplianceParams {
        run_energy_wh: Vec::new(),
        pinned_load_wh: None,
    }];
    let result = appliance::pack_appliances(&one, 1 << 57);
    assert!(
        matches!(&result, Err(eos_models::Error::Undefined(text))
            if text.contains("an array of shape (1, 144115188075855872) takes")),
        "{result:?}"
    );
}

#[test]
fn pack_appliances_slots() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/appliance/pack_appliances_slots")?.calls {
        let slots = two_to(call.arg("power")?, -call.arg("less")?.as_i64()?)?;
        report.add(compare_packed(call, slots)?);
    }
    report.finish();
    Ok(())
}

#[test]
fn appliance_load_wh() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("models/appliance/appliance_load_wh")?.calls {
        // The function writes into `out`: start from its content before the call.
        let mut out = call.arg("out")?.to_f64s()?;
        let actual = appliance::appliance_load_wh(
            &call.arg("run_energy")?.to_ndarray_f64()?,
            &call.arg("run_slots")?.to_ndarray_i64()?,
            &call.arg("pinned")?.to_ndarray_f64()?,
            &call.arg("starts")?.to_i64s()?,
            call.arg("appliance")?.as_usize()?,
            call.arg("slots")?.as_usize()?,
            &mut out,
        );
        assert_eq!(
            call.changed().collect::<Vec<_>>(),
            ["out"],
            "{}",
            call.place()
        );
        report.add(call.compare_after("out", out));
        report.add(compare_outcome(call, actual.map(|()| Value::Null)));
    }
    report.finish();
    Ok(())
}
