//! Replays the golden cases of `parity/targets/devsettingshomeappliance.py`: the home
//! appliance settings and the load validator of `devices/devicesabc.py`.

mod common;

use std::sync::{Arc, OnceLock};

use common::Registry;
use eos_devsettings::devicesabc::validate_home_appliance_load_definition;
use eos_devsettings::homeappliancesettings::home_appliance_common_settings;
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::schema::{ModelClass, Type};
use eos_pydantic::value::{EnumClass, PyErrorValue};

fn settings_class() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(home_appliance_common_settings)
}

/// The enum class of a field.
fn enum_of(name: &str) -> Arc<EnumClass> {
    match &settings_class().field(name).expect("a field").annotation {
        Type::Enum(class) => Arc::clone(class),
        _ => panic!("no enum field {name}"),
    }
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add_waiting(
            settings_class(),
            &[
                "cycle_time_windows",
                "time_windows",
                "earliest_start_datetime",
                "deadline_datetime",
            ],
        );
        registry.add_enums(&[&enum_of("schedule_mode"), &enum_of("deadline_policy")]);
        registry
    })
}

/// The calls of `model_validate_json(strict=True)` with an enum value: pydantic accepts the
/// value of a member from JSON in strict mode, `eos-pydantic` asks for an instance of the
/// enum (a gap of `eos-pydantic`, see `rust/PORTING.md`).
const STRICT_JSON_ENUM: [&str; 4] = [
    "HomeApplianceCommonSettings json_strict full",
    "HomeApplianceCommonSettings json_strict mode unknown",
    "HomeApplianceCommonSettings json_strict mode lower",
    "HomeApplianceCommonSettings json_strict policy unknown",
];

#[test]
fn validate() -> Result<(), Error> {
    common::replay_validate_skipping("devsettings/homeappliance/validate", registry(), |call| {
        STRICT_JSON_ENUM.contains(&call.label.as_str()).then_some(
            "eos-pydantic refuses an enum value of model_validate_json(strict=True) that \
             pydantic accepts",
        )
    })
}

#[test]
fn assign() -> Result<(), Error> {
    common::replay_assign("devsettings/homeappliance/assign", registry())
}

#[test]
fn dump() -> Result<(), Error> {
    common::replay_dump("devsettings/homeappliance/dump", registry())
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
