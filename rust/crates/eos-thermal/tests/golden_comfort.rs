//! Replays the golden cases of `parity/targets/thermalcomfort.py`.

mod common;
mod support;

use std::sync::OnceLock;

use common::{Registry, decode, encode};
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_pydantic::value::Value;
use eos_thermal::presence::presence_estimate;
use eos_thermal::thermalcomfort::{
    apply_comfort_windows, comfort_bands_from_presence, reported_absence_band,
};
use eos_thermal::thermalmodels::{temperature_interval, thermal_comfort_band};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::tzdb::TzSource;
use support::setup;

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add(&[
            thermal_comfort_band(),
            temperature_interval(),
            presence_estimate(),
        ]);
        registry
    })
}

/// The decoded argument `name`.
fn arg(call: &Call, name: &str) -> Result<Value, Error> {
    Ok(decode(call.arg(name)?, registry()))
}

/// The decoded list argument `name`.
fn items(call: &Call, name: &str) -> Result<Vec<Value>, Error> {
    match arg(call, name)? {
        Value::List(items) => Ok(items),
        _ => Err(setup(format!("{name} is a list"))),
    }
}

/// `None` for an argument recorded as `None`.
fn optional(value: &Value) -> Option<&Value> {
    match value {
        Value::None => None,
        value => Some(value),
    }
}

/// The recorder's process: the bundled zones, `TZ=UTC`, a frozen clock.
fn context() -> Context {
    Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(0))
}

fn bands(bands: Vec<Value>) -> Golden {
    Golden::List(bands.iter().map(encode).collect())
}

#[test]
fn comfort_windows() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermalcomfort/apply_comfort_windows")?.calls {
        let (starts, baseline, windows) = (
            items(call, "starts")?,
            items(call, "baseline")?,
            items(call, "windows")?,
        );
        let outcome = with_context(context(), || {
            apply_comfort_windows(&starts, &baseline, &windows).map(bands)
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn comfort_from_presence() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermalcomfort/comfort_bands_from_presence")?.calls {
        let estimates = items(call, "estimates")?;
        let (occupied, unoccupied, reported) = (
            arg(call, "occupied")?,
            arg(call, "unoccupied")?,
            arg(call, "reported_absence")?,
        );
        let (preheat, coasting) = (
            arg(call, "preheat_seconds")?,
            arg(call, "allow_warm_coasting")?,
        );
        let outcome = with_context(context(), || {
            comfort_bands_from_presence(
                &estimates,
                &occupied,
                optional(&unoccupied),
                &preheat,
                &coasting,
                optional(&reported),
            )
            .map(bands)
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn reported_absence_bands() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermalcomfort/reported_absence_band")?.calls {
        let (occupied, unoccupied, minimum) = (
            arg(call, "occupied")?,
            arg(call, "unoccupied")?,
            arg(call, "minimum_temperature_c")?,
        );
        let outcome = with_context(context(), || {
            reported_absence_band(&occupied, optional(&unoccupied), &minimum)
                .map(|band| encode(&band))
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}
