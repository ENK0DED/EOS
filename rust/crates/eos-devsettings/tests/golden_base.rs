//! Replays the golden cases of `parity/targets/devsettingsbase.py`: `DevicesBaseSettings`
//! and `GridConnectionSettings`.

mod common;

use std::sync::OnceLock;

use common::Registry;
use eos_devsettings::devicebasesettings::{
    DEVICE_ID_ALPHABET, device_default_id, device_default_id_from, devices_base_settings,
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
        let ids: Vec<String> = (0..count)
            .map(|_| device_default_id().expect("a readable random source"))
            .collect();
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

/// `OSError(5, "Input/output error")` of the stub of `os.urandom`.
#[derive(Debug)]
struct OsError;

impl std::fmt::Display for OsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[Errno 5] Input/output error")
    }
}

impl eos_numeric::PyException for OsError {
    fn class_name(&self) -> &'static str {
        "OSError"
    }
}

#[test]
fn device_default_id_bytes() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("devsettings/base/device_default_id_bytes")?.calls {
        let bytes: Vec<u8> = call
            .arg("data")?
            .as_list()?
            .iter()
            .map(|byte| u8::try_from(byte.as_i64().expect("an int")).expect("a byte"))
            .collect();
        let mut source = bytes.into_iter();
        let outcome = device_default_id_from(|| source.next().ok_or(OsError)).map(Golden::Str);
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn instance_uuid_is_a_random_version_4_uuid() {
    let first = eos_devsettings::common::instance_uuid();
    let second = eos_devsettings::common::instance_uuid();
    assert_ne!(first, second);
    for uuid in [&first, &second] {
        let parts: Vec<&str> = uuid.split('-').collect();
        let lengths: Vec<usize> = parts.iter().map(|part| part.len()).collect();
        assert_eq!(lengths, [8, 4, 4, 4, 12], "{uuid}");
        assert!(
            uuid.chars().all(|c| c == '-' || c.is_ascii_hexdigit()),
            "{uuid}"
        );
        assert!(parts[2].starts_with('4'), "version 4: {uuid}");
        assert!("89ab".contains(&parts[3][..1]), "variant: {uuid}");
    }
    // Random, not a counter: the first 8 digits of a counter UUID are all zero.
    assert!(first[..8] != *"00000000" || second[..8] != *"00000000");
}
