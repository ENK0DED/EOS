//! Helpers of the golden tests of the SAM databases.

use std::path::{Path, PathBuf};

use eos_parity::Value;
use eos_pvlib::prediction::pvforecastpvlib::update_cec_database;
use eos_pvlib::sam::{SamDatabase, SamModel, SamValue};

/// Returns bytes as lowercase hex, as `hexdigest` writes a digest.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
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
    Path::new(&home).join(".cache/eos-venv-d7ec2cbe/lib/python3.13/site-packages/pvlib/data")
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

/// Returns a text as `_text_bytes` of the target writes it: the number of its UTF-8 bytes,
/// a colon and the bytes.
fn text_bytes(text: &str) -> Vec<u8> {
    [text.len().to_string().as_bytes(), b":", text.as_bytes()].concat()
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
        SamValue::Str(text) => (4, [b"s", text_bytes(text).as_slice(), b"\n"].concat()),
    }
}

/// Returns the digest of a database as `_digest` of the target computes it. Texts are
/// written after their length and the dtypes are part of it, so that two databases with
/// other names, texts or dtypes have other digests.
pub fn digest(database: &SamDatabase) -> Value {
    use sha2::{Digest, Sha256};
    let parameters = database.parameters();
    let mut rows: Vec<Sha256> = parameters.iter().map(|_| Sha256::new()).collect();
    let mut kinds = vec![[0_i64; 5]; parameters.len()];
    for model in database.models() {
        for (row, (_, value)) in model.items().enumerate() {
            let (kind, bytes) = cell(value);
            rows[row].update(&bytes);
            kinds[row][kind] += 1;
        }
    }
    let mut names = Sha256::new();
    for name in database.names() {
        names.update(text_bytes(name));
        names.update(b"\n");
    }
    let mut dtypes = Sha256::new();
    for model in database.models() {
        dtypes.update(model.dtype().name().as_bytes());
        dtypes.update(b"\n");
    }
    Value::map([
        (
            "parameters",
            Value::list(parameters.iter().map(String::as_str)),
        ),
        (
            "count",
            Value::Int(i64::try_from(database.len()).expect("a small count")),
        ),
        ("names", Value::Str(hex(&names.finalize()))),
        ("dtypes", Value::Str(hex(&dtypes.finalize()))),
        (
            "rows",
            Value::list(rows.into_iter().map(|row| Value::Str(hex(&row.finalize())))),
        ),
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
