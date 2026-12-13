//! Replays the case `providersettings/computed` of `parity/targets/providersettings.py`:
//! each computed field of every settings model on its own, also of the models whose
//! instances lack a date field and whose dumps are therefore skipped.

#[path = "../../eos-pydantic/tests/common/mod.rs"]
mod common;
mod support;

use eos_parity::Error;

#[test]
fn computed_fields_of_the_settings_models() -> Result<(), Error> {
    support::replay_computed("providersettings/computed")
}
