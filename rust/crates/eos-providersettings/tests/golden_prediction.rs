//! Replays the cases of step 4 of `parity/targets/providersettings.py`: the settings of
//! the general prediction and the presence.

#[path = "../../eos-pydantic/tests/common/mod.rs"]
mod common;
mod support;

use eos_parity::Error;

#[test]
fn validation_of_prediction_and_presence_settings() -> Result<(), Error> {
    support::replay_validate("providersettings/prediction/validate")
}

#[test]
fn validation_of_each_field_of_prediction_and_presence_settings() -> Result<(), Error> {
    support::replay_validate_field("providersettings/prediction/validate_field")
}

#[test]
fn assignment_to_prediction_and_presence_settings() -> Result<(), Error> {
    support::replay_assign("providersettings/prediction/assign")
}

#[test]
fn dumps_of_prediction_and_presence_settings() -> Result<(), Error> {
    support::replay_dump("providersettings/prediction/dump")
}

#[test]
fn declarations_of_prediction_and_presence_settings_match_the_field_descriptions()
-> Result<(), Error> {
    support::replay_describe("providersettings/prediction/describe")
}
