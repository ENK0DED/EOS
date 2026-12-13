//! Replays the cases of step 2 of `parity/targets/providersettings.py`: the settings of
//! the load and weather providers.

#[path = "../../eos-pydantic/tests/common/mod.rs"]
mod common;
mod support;

use eos_parity::Error;

#[test]
fn validation_of_load_and_weather_settings() -> Result<(), Error> {
    support::replay_validate("providersettings/loadweather/validate")
}

#[test]
fn validation_of_each_field_of_load_and_weather_settings() -> Result<(), Error> {
    support::replay_validate_field("providersettings/loadweather/validate_field")
}

#[test]
fn assignment_to_load_and_weather_settings() -> Result<(), Error> {
    support::replay_assign("providersettings/loadweather/assign")
}

#[test]
fn dumps_of_load_and_weather_settings() -> Result<(), Error> {
    support::replay_dump("providersettings/loadweather/dump")
}

#[test]
fn declarations_of_load_and_weather_settings_match_the_field_descriptions() -> Result<(), Error> {
    support::replay_describe("providersettings/loadweather/describe")
}
