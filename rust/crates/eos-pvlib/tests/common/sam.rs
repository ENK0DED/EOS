//! Helpers of the golden tests of the SAM databases.

use std::path::{Path, PathBuf};

use eos_parity::Value;
use eos_pvlib::prediction::pvforecastpvlib::update_cec_database;
use eos_pvlib::sam::{SamDatabase, SamModel, SamValue};

/// Returns the CRC-32 of zlib of some bytes, continued from `crc`.
pub fn crc32(crc: u32, bytes: &[u8]) -> u32 {
    let mut crc = !crc;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// Returns the data folder of the reference with its SAM library files.
pub fn eos_data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../src/akkudoktoreos/data")
}

/// Returns the data folder of pvlib, which holds the libraries bundled with it.
///
/// It is the one of the environment of the reference (`rust/AGENTS.md`). The environment
/// variable `EOS_PVLIB_DATA_DIR` names another folder.
pub fn pvlib_data() -> PathBuf {
    if let Some(folder) = std::env::var_os("EOS_PVLIB_DATA_DIR") {
        return PathBuf::from(folder);
    }
    let home = std::env::var_os("HOME").expect("HOME is set");
    Path::new(&home).join(".cache/eos-venv/lib/python3.13/site-packages/pvlib/data")
}

/// Returns the text of a SAM library file named as in the golden cases:
/// `eos/<file>` or `pvlib/<name of the database>`.
pub fn sam_text(source: &str) -> String {
    let path = match source.split_once('/') {
        Some(("eos", file)) => eos_data().join(file),
        Some(("pvlib", "CECMod")) => pvlib_data().join("sam-library-cec-modules-2019-03-05.csv"),
        Some(("pvlib", "cecinverter")) => {
            pvlib_data().join("sam-library-cec-inverters-2019-03-05.csv")
        }
        _ => panic!("SAM library {source} is not known"),
    };
    std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{} cannot be read: {error}", path.display()))
}

/// Returns the module or the inverter database of the reference, built from the files.
pub fn cec_database(device_type: &str) -> SamDatabase {
    let (sam, pvlib, emhass) = match device_type {
        "module" => (
            "eos/cec_modules.csv",
            "pvlib/CECMod",
            "eos/emhass_modules.csv",
        ),
        "inverter" => (
            "eos/cec_inverters.csv",
            "pvlib/cecinverter",
            "eos/emhass_inverters.csv",
        ),
        other => panic!("device type {other} is not known"),
    };
    update_cec_database(&sam_text(sam), &sam_text(pvlib), &sam_text(emhass))
        .expect("the files are SAM libraries")
}

/// Returns a value as `_cell` of the target writes it, with the index of its type.
fn cell(value: &SamValue) -> (usize, Vec<u8>) {
    match value {
        SamValue::Bool(flag) => (
            0,
            if *flag {
                b"b1\n".to_vec()
            } else {
                b"b0\n".to_vec()
            },
        ),
        SamValue::Int(int) => (1, format!("i{int}\n").into_bytes()),
        SamValue::Float(float) if float.is_nan() => (3, b"n\n".to_vec()),
        SamValue::Float(float) => {
            let hex: String = float
                .to_le_bytes()
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            (2, format!("f{hex}\n").into_bytes())
        }
        SamValue::Str(text) => (4, format!("s{text}\n").into_bytes()),
    }
}

/// Returns the digest of a database as `_digest` of the target computes it.
pub fn digest(database: &SamDatabase) -> Value {
    let parameters = database.parameters();
    let mut rows = vec![0_u32; parameters.len()];
    let mut kinds = vec![[0_i64; 5]; parameters.len()];
    for model in database.models() {
        for (row, (_, value)) in model.items().enumerate() {
            let (kind, bytes) = cell(value);
            rows[row] = crc32(rows[row], &bytes);
            kinds[row][kind] += 1;
        }
    }
    let names = crc32(0, database.names().join("\n").as_bytes());
    Value::map([
        (
            "parameters",
            Value::list(parameters.iter().map(String::as_str)),
        ),
        (
            "count",
            Value::Int(i64::try_from(database.len()).expect("a small count")),
        ),
        ("names", Value::Int(i64::from(names))),
        ("rows", Value::list(rows.iter().map(|&crc| i64::from(crc)))),
        (
            "kinds",
            Value::list(
                kinds
                    .iter()
                    .map(|counts| Value::list(counts.iter().copied())),
            ),
        ),
    ])
}

/// Returns a value of a database as a result value.
pub fn value(value: &SamValue) -> Value {
    match value {
        SamValue::Bool(flag) => Value::Bool(*flag),
        SamValue::Int(int) => Value::Int(*int),
        SamValue::Float(float) => Value::Float(*float),
        SamValue::Str(text) => Value::Str(text.to_string()),
    }
}

/// Returns the values of a product by parameter as a result value.
pub fn values(model: &SamModel<'_>) -> Value {
    Value::map(
        model
            .items()
            .map(|(parameter, entry)| (parameter, value(entry))),
    )
}

/// Returns a recorded Python value as a value of a database.
pub fn sam_value(recorded: &Value) -> SamValue {
    match recorded {
        Value::Bool(flag) => SamValue::Bool(*flag),
        Value::Int(int) => SamValue::Int(*int),
        Value::Float(float) => SamValue::Float(*float),
        Value::Str(text) => SamValue::Str(text.as_str().into()),
        other => panic!("{} is not a value of a database", other.describe()),
    }
}
