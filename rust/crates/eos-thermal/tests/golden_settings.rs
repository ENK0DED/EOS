//! Replays the golden cases of `parity/targets/thermalsettings.py`.

mod common;
mod support;

use std::sync::OnceLock;

use common::{Registry, decode, encode};
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_pydantic::model::{Error as ModelError, model_construct, model_validate, setattr};
use eos_pydantic::value::Value;
use eos_thermal::thermaldistribution as td;
use eos_thermal::thermalmodels::{
    thermal_building_rc2_parameters, thermal_comfort_band, thermal_rc2_parameters,
};
use eos_thermal::thermalsettings::{
    common_measurement_quantities, require_thermal_control_disabled, thermal_common_settings,
    thermal_distribution_measurement_bindings, thermal_distribution_observer_settings,
    thermal_zone_settings, zone_measurement_quantities,
};
use eos_thermal::thermaltracking::thermal_tracking_settings;
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::tzdb::TzSource;
use support::{error_element, setup};

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add(&[
            thermal_comfort_band(),
            thermal_rc2_parameters(),
            thermal_building_rc2_parameters(),
            td::distribution_temperature_bounds_model(),
            td::direct_distribution_settings(),
            td::air_fan_level(),
            td::air_distribution_settings(),
            td::water_buffer_settings(),
            td::water_distribution_settings(),
            thermal_tracking_settings(),
            thermal_distribution_measurement_bindings(),
            thermal_distribution_observer_settings(),
            thermal_zone_settings(),
            thermal_common_settings(),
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

/// `[class, message]` of an error of `eos-pydantic`.
fn model_error(error: &ModelError) -> Golden {
    let (class, message) = match error {
        ModelError::Validation(error) => ("ValidationError".to_owned(), error.to_string()),
        ModelError::Raised(raised) => (raised.class.clone(), raised.message.clone()),
    };
    Golden::List(vec![Golden::Str(class), Golden::Str(message)])
}

#[test]
fn control_disabled() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermalsettings/require_thermal_control_disabled")?.calls {
        let settings = arg(call, "settings")?;
        let outcome = match require_thermal_control_disabled(&settings) {
            Ok(()) => Golden::map([("value", Golden::Null)]),
            Err(error) => Golden::map([("error", error_element(&error))]),
        };
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn assignments() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermalsettings/assign")?.calls {
        let class = registry().model(call.arg("model")?.as_str()?);
        let Value::Dict(fields) = arg(call, "fields")? else {
            return Err(setup("the fields are a dict"));
        };
        let (name, value) = (call.arg("name")?.as_str()?, arg(call, "value")?);
        let construct = call.arg("construct")?.as_bool()?;
        let outcome = with_context(context(), || -> Result<Golden, Error> {
            let mut instance = if construct {
                let values = fields
                    .iter()
                    .map(|(key, item)| {
                        Ok((
                            key.as_str_like().ok_or_else(|| setup("a key"))?.to_owned(),
                            item.clone(),
                        ))
                    })
                    .collect::<Result<Vec<_>, Error>>()?;
                model_construct(class, values).map_err(|e| setup(e.message))?
            } else {
                model_validate(class, &Value::Dict(fields.clone()), None)
                    .map_err(|e| setup(format!("{e:?}")))?
            };
            Ok(match setattr(&mut instance, name, value.clone()) {
                Ok(()) => Golden::map([("value", encode(&instance))]),
                Err(error) => Golden::map([("error", model_error(&error))]),
            })
        })?;
        report.add(call.compare_result(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn measurement_quantities() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("thermalsettings/measurement_quantities")?.calls {
        let model = call.arg("model")?.as_str()?;
        let fields = arg(call, "fields")?;
        let instance = with_context(context(), || {
            model_validate(registry().model(model), &fields, None)
        })
        .map_err(|e| setup(format!("{e:?}")))?;
        let quantities = if model == "ThermalZoneSettings" {
            zone_measurement_quantities(&instance)
        } else {
            common_measurement_quantities(&instance)
        };
        report.add(call.compare_outcome(quantities.map(|items| {
            Golden::list(
                items
                    .iter()
                    .map(|(key, quantity)| Golden::list([key.as_str(), *quantity])),
            )
        })));
    }
    report.finish();
    Ok(())
}
