//! Replays the golden cases of `parity/targets/thermaltracking.py`.

mod common;
mod support;

use std::sync::OnceLock;

use common::{Registry, decode, encode};
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_pydantic::value::Value;
use eos_thermal::presence::presence_correction;
use eos_thermal::thermalmodels::{temperature_interval, thermal_comfort_band, thermal_plan};
use eos_thermal::thermaltracking::{
    ThermalTrackingPolicy, current_interval, maximum_for_target, thermal_tracking_operator,
    thermal_tracking_presence, thermal_tracking_proposal, thermal_tracking_request,
    thermal_tracking_settings, thermal_tracking_source,
};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::tzdb::TzSource;
use support::{error_element, setup};

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add(&[
            thermal_comfort_band(),
            temperature_interval(),
            thermal_plan(),
            presence_correction(),
            thermal_tracking_settings(),
            thermal_tracking_operator(),
            thermal_tracking_presence(),
            thermal_tracking_source(),
            thermal_tracking_request(),
            thermal_tracking_proposal(),
        ]);
        registry
    })
}

/// The decoded argument `name`.
fn arg(call: &Call, name: &str) -> Result<Value, Error> {
    Ok(decode(call.arg(name)?, registry()))
}

/// The recorder's process: the bundled zones, `TZ=UTC`, a frozen clock.
fn context() -> Context {
    Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(0))
}

#[test]
fn propose_sequences() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermaltracking/propose")?.calls {
        let Golden::List(steps) = call.arg("steps")? else {
            return Err(setup("the steps are a list"));
        };
        let recorded = with_context(context(), || -> Result<Golden, Error> {
            let mut policy = ThermalTrackingPolicy::new();
            let mut recorded = Vec::with_capacity(steps.len());
            for step in steps {
                let field = |name: &str| -> Result<Value, Error> {
                    Ok(decode(step.get(name)?, registry()))
                };
                let (settings, request, now) =
                    (field("settings")?, field("request")?, field("now")?);
                let outcome = match policy.propose(&settings, &request, &now) {
                    Ok(proposal) => Golden::map([("value", encode(&proposal))]),
                    Err(error) => Golden::map([("error", error_element(&error))]),
                };
                let state = Golden::map(
                    policy
                        .state()
                        .into_iter()
                        .map(|(name, value)| (name, encode(&value))),
                );
                recorded.push(Golden::map([("outcome", outcome), ("state", state)]));
            }
            Ok(Golden::List(recorded))
        })?;
        report.add(call.compare_result(recorded));
    }
    report.finish();
    Ok(())
}

#[test]
fn maximum_targets() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermaltracking/maximum_for_target")?.calls {
        let (settings, manual) = (arg(call, "settings")?, arg(call, "manual_target_c")?);
        let outcome = with_context(context(), || {
            maximum_for_target(&settings, &manual).map(|value| encode(&value))
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn current_intervals() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermaltracking/current_interval")?.calls {
        let (plan, now) = (arg(call, "plan")?, arg(call, "now")?);
        let outcome = with_context(context(), || {
            current_interval(&plan, &now).map(|band| encode(&band.unwrap_or(Value::None)))
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}
