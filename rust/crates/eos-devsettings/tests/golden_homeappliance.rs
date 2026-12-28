//! Replays the golden cases of `parity/targets/devsettingshomeappliance.py`: the home
//! appliance settings and the load validator of `devices/devicesabc.py`.

mod common;

use std::sync::{Arc, OnceLock};

use common::Registry;
use eos_devsettings::devicesabc::{
    consumer_deadline_policy, consumer_schedule_mode, validate_home_appliance_load_definition,
};
use eos_devsettings::homeappliancesettings::home_appliance_common_settings;
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::schema::ModelClass;
use eos_pydantic::value::PyErrorValue;

fn settings_class() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(home_appliance_common_settings)
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add(&[settings_class()]);
        registry.add_enums(&[&consumer_schedule_mode(), &consumer_deadline_policy()]);
        registry
    })
}

#[test]
fn validate() -> Result<(), Error> {
    common::replay_validate("devsettings/homeappliance/validate", registry())
}

#[test]
fn assign() -> Result<(), Error> {
    common::replay_assign("devsettings/homeappliance/assign", registry())
}

#[test]
fn dump() -> Result<(), Error> {
    common::replay_dump("devsettings/homeappliance/dump", registry())
}

/// The bounds of a run without timezone are local time at the site.
#[test]
fn to_site_datetime() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("devsettings/homeappliance/to_site_datetime")?.calls {
        let data = common::golden::plain(call.arg("document")?);
        let timezone = common::golden::timezone(call);
        let settings = eos_devsettings::sitetime::validating_with(timezone, || {
            eos_pydantic::model::model_validate(settings_class(), &data, None)
        });
        let settings = settings.expect("valid settings");
        let eos_pydantic::value::Value::Model(settings) = &settings else {
            panic!("not a model");
        };
        let bounds = ["earliest_start_datetime", "deadline_datetime"]
            .map(|name| common::golden::moment_value(settings.get(name).expect("a bound")));
        report.add(call.compare_result(Golden::List(bounds.to_vec())));
    }
    report.finish();
    Ok(())
}

#[test]
fn describe() -> Result<(), Error> {
    common::replay_describe("devsettings/homeappliance/describe", registry())
}

/// An exception of the load validator: its class and message.
#[derive(Debug)]
struct PythonError(PyErrorValue);

impl std::fmt::Display for PythonError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0.message)
    }
}

impl eos_numeric::PyException for PythonError {
    fn class_name(&self) -> &'static str {
        eos_devsettings::common::static_class(&self.0.class)
    }
}

#[test]
fn load_definition() -> Result<(), Error> {
    let mut report = Report::new();
    let case = Case::load("devsettings/homeappliance/validate_home_appliance_load_definition")?;
    for call in &case.calls {
        let arg = |name: &str| common::decode(call.arg(name).expect("an argument"), registry());
        let outcome = validate_home_appliance_load_definition(
            &arg("load_profile_power_w"),
            &arg("load_profile_interval_seconds"),
            &arg("consumption_wh"),
            &arg("duration_h"),
        )
        .map(|()| Golden::Null)
        .map_err(PythonError);
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}
