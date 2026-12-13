//! Replays the cases of step 3 of `parity/targets/providersettings.py`: the settings of
//! the PV forecast providers and planes.

#[path = "../../eos-pydantic/tests/common/mod.rs"]
mod common;
mod support;

use eos_parity::Error;

#[test]
fn validation_of_pv_forecast_settings() -> Result<(), Error> {
    support::replay_validate("providersettings/pv/validate")
}

#[test]
fn validation_of_each_field_of_pv_forecast_settings() -> Result<(), Error> {
    support::replay_validate_field("providersettings/pv/validate_field")
}

#[test]
fn assignment_to_pv_forecast_settings() -> Result<(), Error> {
    support::replay_assign("providersettings/pv/assign")
}

#[test]
fn dumps_of_pv_forecast_settings() -> Result<(), Error> {
    support::replay_dump("providersettings/pv/dump")
}

#[test]
fn declarations_of_pv_forecast_settings_match_the_field_descriptions() -> Result<(), Error> {
    support::replay_describe("providersettings/pv/describe")
}

#[test]
fn validation_of_resolution_minutes_past_the_digits_of_str() -> Result<(), Error> {
    support::replay_validate_power("providersettings/pv/validate_power")
}

#[test]
fn assignment_of_resolution_minutes_past_the_digits_of_str() -> Result<(), Error> {
    support::replay_assign_power("providersettings/pv/assign_power")
}

#[test]
fn migration_of_legacy_pv_settings_called_directly() -> Result<(), Error> {
    support::replay_normalize("providersettings/pv/normalize")
}
