//! Replay planninginput against the same whole-device representation as eos-models.
mod common;
#[path = "../../eos-models/tests/common/mod.rs"]
mod models;
mod support;

use eos_heatpump::heatpump::{
    HeatPumpDefrostSettings, HeatPumpElectricalSettings, HeatPumpProfile, Validated,
};
use eos_numeric::NdArray;
use eos_parity::{Call, Case, Error, Exempt, Report, Tolerance, Value as Golden};
use eos_pydantic::model::model_validate;
use eos_thermal::planninginput::{
    PerSlot, PlanningOptions, build_thermal_device, steady_reference, within_electric_limit,
};
use eos_thermal::thermalmodels::thermal_comfort_band;
use models::{floats, number, owned_values};
use support::{plain, setup};

#[test]
fn reference_states() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermalplanninginput/steady_reference")?.calls {
        let result = steady_reference(
            &call.arg("a")?.to_ndarray_f64()?,
            &call.arg("b")?.to_f64s()?,
            &call.arg("e")?.to_f64s()?,
            call.arg("outdoor_c")?.as_f64()?,
            call.arg("room_c")?.as_f64()?,
        );
        report.add(call.compare_outcome(result.map(|(state, heat)| {
            Golden::list([Golden::from(state.as_slice()), Golden::Float(heat)])
        })));
    }
    report.finish();
    Ok(())
}

#[test]
fn electric_cut() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermalplanninginput/within_electric_limit")?.calls {
        owned_values(call);
        let result = within_electric_limit(
            &floats(call.arg("heat")?)?,
            &floats(call.arg("power")?)?,
            call.arg("limit_w")?.as_f64()?,
        );
        report.add(call.compare_outcome(
            result.map(|(heat, power)| Golden::list([Golden::list(heat), Golden::list(power)])),
        ));
    }
    report.finish();
    Ok(())
}

enum Input {
    Scalar(f64),
    Series(Vec<f64>),
}

impl Input {
    fn parse(value: &Golden) -> Result<Option<Self>, Error> {
        Ok(match value {
            Golden::Null => None,
            Golden::List(_) => Some(Self::Series(floats(value)?)),
            v => Some(Self::Scalar(number(v)?)),
        })
    }

    fn per_slot(&self) -> PerSlot<'_> {
        match self {
            Self::Scalar(x) => PerSlot::Scalar(*x),
            Self::Series(values) => PerSlot::Series(values),
        }
    }
}

fn weights(value: &Golden) -> Result<NdArray<f64>, Error> {
    let rows = value
        .as_list()?
        .iter()
        .map(floats)
        .collect::<Result<Vec<_>, _>>()?;
    let shape = [rows.len(), rows.first().map_or(0, Vec::len)];
    NdArray::from_vec(&shape, rows.into_iter().flatten().collect()).map_err(setup)
}

fn device(call: &Call) -> Result<eos_thermal::Result<Golden>, Error> {
    let building = support::room_model(call.arg("building")?)?;
    let dist = support::distribution(call.arg("distribution")?)?;
    let profile =
        Validated::<HeatPumpProfile>::validate(&plain(call.arg("profile")?)?).map_err(setup)?;
    let bands = call
        .arg("bands")?
        .as_list()?
        .iter()
        .map(|b| {
            model_validate(thermal_comfort_band(), &plain(b)?, None)
                .map_err(|e| setup(format!("{e:?}")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let args = call.arg("options")?;
    let fields = args.as_map()?;
    let get = |key| fields.get(key).filter(|v| !v.is_null());
    let outdoor = floats(args.get("outdoor_c")?)?;
    let initial = floats(args.get("initial_temperature_c")?)?;
    let delivery = Input::parse(args.get("delivery_temperature_c")?)?;
    let protection = fields
        .get("protection_min_c")
        .map(Input::parse)
        .transpose()?;
    let source = get("source_temperature_c").map(floats).transpose()?;
    let humidity = get("relative_humidity").map(floats).transpose()?;
    let blocked = get("blocked")
        .map(|v| {
            v.as_list()?
                .iter()
                .map(Golden::as_bool)
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?;
    let fans = get("fan_levels")
        .map(|v| {
            v.as_list()?
                .iter()
                .map(|v| v.as_str().map(str::to_owned))
                .collect::<Result<Vec<_>, _>>()
        })
        .transpose()?;
    let room = get("reference_room_c")
        .map(Input::parse)
        .transpose()?
        .flatten();
    let under = get("under_weight").map(weights).transpose()?;
    let mut options = PlanningOptions {
        comfort_shortfall_c: get("comfort_shortfall_c").map(number).transpose()?,
        blocked: blocked.as_deref(),
        fan_levels: fans.as_deref(),
        source_temperature_c: source.as_deref(),
        relative_humidity: humidity.as_deref(),
        under_weight: under.as_ref(),
        reference_room_c: room.as_ref().map(Input::per_slot),
        max_electric_power_w: get("max_electric_power_w").map(number).transpose()?,
        ..Default::default()
    };
    if let Some(v) = get("slot_seconds") {
        options.slot_seconds = number(v)?;
    }
    if let Some(v) = get("first_slot_fraction") {
        options.first_slot_fraction = number(v)?;
    }
    if let Some(v) = get("assumed_thermal_load_fraction") {
        options.assumed_thermal_load_fraction = number(v)?;
    }
    if let Some(v) = get("allow_clamped_rating") {
        options.allow_clamped_rating = v.as_bool()?;
    }
    if let Some(v) = get("initial_running") {
        options.initial_running = v.as_bool()?;
    }
    if let Some(v) = get("name") {
        options.name = v.as_str()?;
    }
    if let Some(v) = &protection {
        options.protection_min_c = v.as_ref().map(Input::per_slot);
    }
    if let Some(v) = get("electrical") {
        options.electrical = Validated::<HeatPumpElectricalSettings>::validate(&plain(v)?)
            .map_err(setup)?
            .into_value();
    }
    if let Some(v) = get("defrost") {
        options.defrost = Validated::<HeatPumpDefrostSettings>::validate(&plain(v)?)
            .map_err(setup)?
            .into_value();
    }
    Ok(build_thermal_device(
        &building,
        &dist,
        &profile,
        &outdoor,
        &bands,
        &initial,
        delivery.as_ref().map(Input::per_slot),
        &options,
    )
    .map(|unit| models::thermal_value(&unit)))
}

#[test]
fn complete_devices() -> Result<(), Error> {
    let mut report = Report::new();
    // The steady solve differed by at most 8e-16 relative in °C and W.
    let reference = Tolerance::tighter(Exempt::ThermalReference, 1e-12);
    for call in &Case::load("thermalplanninginput/build_thermal_device")?.calls {
        owned_values(call);
        let result = device(call)?;
        report.add(call.compare_outcome_close(result, &reference));
    }
    report.finish();
    Ok(())
}
