//! Replays the golden cases of `parity/targets/devsettingsbase.py`: `DevicesBaseSettings`
//! and `GridConnectionSettings`.

mod common;

use std::sync::OnceLock;

use common::Registry;
use eos_devsettings::devicebasesettings::{
    DEVICE_ID_ALPHABET, device_default_id, devices_base_settings,
};
use eos_devsettings::gridsettings::grid_connection_settings;
use eos_parity::{Case, Error, Report, Value as Golden};

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add(&[&devices_base_settings(), &grid_connection_settings()]);
        registry
    })
}

#[test]
fn validate() -> Result<(), Error> {
    common::replay_validate("devsettings/base/validate", registry())
}

#[test]
fn assign() -> Result<(), Error> {
    common::replay_assign("devsettings/base/assign", registry())
}

#[test]
fn dump() -> Result<(), Error> {
    common::replay_dump("devsettings/base/dump", registry())
}

#[test]
fn describe() -> Result<(), Error> {
    common::replay_describe("devsettings/base/describe", registry())
}

#[test]
fn device_default_id_shape() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("devsettings/base/device_default_id_shape")?.calls {
        let count = usize::try_from(call.arg("count")?.as_i64()?).expect("a count");
        let ids: Vec<String> = (0..count).map(|_| device_default_id()).collect();
        let mut lengths: Vec<i64> = ids
            .iter()
            .map(|id| i64::try_from(id.chars().count()).expect("short"))
            .collect();
        lengths.sort_unstable();
        lengths.dedup();
        let mut distinct = ids.clone();
        distinct.sort();
        distinct.dedup();
        report.add(
            call.compare_result(Golden::map([
                (
                    "lengths",
                    Golden::List(lengths.into_iter().map(Golden::Int).collect()),
                ),
                (
                    "in_alphabet",
                    Golden::Bool(
                        ids.iter()
                            .all(|id| id.chars().all(|c| DEVICE_ID_ALPHABET.contains(c))),
                    ),
                ),
                ("distinct", Golden::Bool(distinct.len() == ids.len())),
                ("alphabet", Golden::Str(DEVICE_ID_ALPHABET.into())),
            ])),
        );
    }
    report.finish();
    Ok(())
}
