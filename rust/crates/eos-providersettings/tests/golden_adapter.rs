//! Replays the cases of step 5 of `parity/targets/providersettings.py`: the Home
//! Assistant, Node-RED and adapter settings.

#[path = "../../eos-pydantic/tests/common/mod.rs"]
mod common;
mod support;

use eos_parity::{Case, Error, Exception, Report};
use eos_providersettings::idna;

#[test]
fn validation_of_adapter_settings() -> Result<(), Error> {
    support::replay_validate("providersettings/adapter/validate")
}

#[test]
fn validation_of_each_field_of_adapter_settings() -> Result<(), Error> {
    support::replay_validate_field("providersettings/adapter/validate_field")
}

#[test]
fn assignment_to_adapter_settings() -> Result<(), Error> {
    support::replay_assign("providersettings/adapter/assign")
}

#[test]
fn dumps_of_adapter_settings() -> Result<(), Error> {
    support::replay_dump("providersettings/adapter/dump")
}

#[test]
fn declarations_of_adapter_settings_match_the_field_descriptions() -> Result<(), Error> {
    support::replay_describe("providersettings/adapter/describe")
}

#[test]
fn host_names_are_encoded_by_the_codec_idna() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("providersettings/adapter/idna")?.calls {
        let outcome = idna::encode(call.arg("name")?.as_str()?)
            .map_err(|error| Exception::new("UnicodeEncodeError", error.message));
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn adapter_provider_ids_of_the_stand_in_match_the_adapters() -> Result<(), Error> {
    support::replay_adapter_provider_ids("providersettings/adapter_provider_ids")
}

#[test]
fn home_assistant_computed_fields_per_runtime_state() -> Result<(), Error> {
    support::replay_initialized_homeassistant("providersettings/initialized_homeassistant")
}
