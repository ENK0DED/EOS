//! Replays the cases of step 1 of `parity/targets/providersettings.py`: the settings of
//! the electricity price, fee and feed-in tariff providers.

#[path = "../../eos-pydantic/tests/common/mod.rs"]
mod common;
mod support;

use eos_parity::Error;

#[test]
fn provider_ids_of_the_stand_in_are_those_of_the_reference() -> Result<(), Error> {
    support::replay_provider_ids("providersettings/provider_ids")
}

#[test]
fn validation_of_price_settings() -> Result<(), Error> {
    support::replay_validate("providersettings/price/validate")
}

#[test]
fn validation_of_each_field_of_price_settings() -> Result<(), Error> {
    support::replay_validate_field("providersettings/price/validate_field")
}

#[test]
fn assignment_to_price_settings() -> Result<(), Error> {
    support::replay_assign("providersettings/price/assign")
}

#[test]
fn dumps_of_price_settings() -> Result<(), Error> {
    support::replay_dump("providersettings/price/dump")
}

#[test]
fn declarations_of_price_settings_match_the_field_descriptions() -> Result<(), Error> {
    support::replay_describe("providersettings/price/describe")
}
