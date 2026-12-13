//! Replays the cases of step 5 of `parity/targets/providersettings.py`: the household
//! balance, measurement channel, measurement and battery capacity settings.

#[path = "../../eos-pydantic/tests/common/mod.rs"]
mod common;
mod support;

use eos_parity::Error;

#[test]
fn validation_of_measurement_settings() -> Result<(), Error> {
    support::replay_validate("providersettings/measurement/validate")
}

#[test]
fn validation_of_each_field_of_measurement_settings() -> Result<(), Error> {
    support::replay_validate_field("providersettings/measurement/validate_field")
}

#[test]
fn assignment_to_measurement_settings() -> Result<(), Error> {
    support::replay_assign("providersettings/measurement/assign")
}

#[test]
fn dumps_of_measurement_settings() -> Result<(), Error> {
    support::replay_dump("providersettings/measurement/dump")
}

#[test]
fn declarations_of_measurement_settings_match_the_field_descriptions() -> Result<(), Error> {
    support::replay_describe("providersettings/measurement/describe")
}

#[test]
fn record_attributes_of_the_stand_in_match_data_record() -> Result<(), Error> {
    support::replay_record_attribute("providersettings/record_attribute")
}

#[test]
fn record_attributes_once_config_and_ems_are_initialized() -> Result<(), Error> {
    support::replay_initialized_record_attributes("providersettings/initialized_record_attributes")
}

#[test]
fn household_values_that_repr_cannot_write() -> Result<(), Error> {
    support::replay_unformatted("providersettings/measurement/unformatted")
}
