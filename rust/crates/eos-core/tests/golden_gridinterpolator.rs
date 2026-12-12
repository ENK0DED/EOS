//! Replays the golden cases of `configured_grid_interpolator_backend` and of the bundled
//! table loaded by its path (`parity/targets/coregrid.py`). The recorder changes into the
//! repository and passes paths relative to it; here the test changes into it
//! (`common::in_folder`).

mod common;

use std::fs;
use std::path::PathBuf;

use common::{build, in_folder};
use eos_core::gridinterpolator::{self as gi, ConfiguredBackend, SwitchableGridInterpolator};
use eos_core::pathlib::{Fs, PyPath};
use eos_parity::{Call, Case, Error, PyException, Report, Value};

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../..")
}

/// The setting the recorder's `get_config` stand-in gives.
fn setting(call: &Call) -> Result<ConfiguredBackend<'_>, Error> {
    let value = call.arg("value")?;
    Ok(match call.arg("source")?.as_str()? {
        "value" | "enum" => match value {
            Value::Str(text) => ConfiguredBackend::Text(text),
            _ => ConfiguredBackend::Other,
        },
        _ => ConfiguredBackend::Unavailable,
    })
}

#[test]
fn configured_grid_interpolator_backend_of() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/gridinterpolator/configured_grid_interpolator_backend_of")?.calls
    {
        let backend = gi::configured_grid_interpolator_backend(setting(call)?);
        report.add(call.compare_result(backend.as_str()));
    }
    report.finish();
    Ok(())
}

#[test]
fn configured_table_values() -> Result<(), Error> {
    let fs = Fs::new(repository());
    let mut report = Report::new();
    for call in &Case::load("core/gridinterpolator/configured_table_values")?.calls {
        let backend = gi::configured_grid_interpolator_backend(setting(call)?);
        let xi = call.arg("xi")?.to_ndarray_f64()?;
        let path = PyPath::new(call.arg("table")?.as_str()?);
        let outcome = in_folder(&repository(), || {
            gi::load_grid_interpolator_path(&fs, &path).and_then(|linear| {
                SwitchableGridInterpolator::new(linear)
                    .call(backend, &xi)
                    .map_err(gi::LoadError::Table)
            })
        })?;
        report.add(call.compare_outcome(outcome.as_ref().map(Value::from).map_err(Clone::clone)));
    }
    report.finish();
    Ok(())
}

/// The files of the recorder's `_tree` below a new folder: bytes, `None` for a folder,
/// `"bundled"` for a copy of the bundled table.
fn tree_of(files: &Value) -> Result<common::Tree, Error> {
    let tree = build(&Value::List(Vec::new()))?;
    let io = |e: std::io::Error| Error::Value(e.to_string());
    for entry in files.as_list()? {
        let entry = entry.as_list()?;
        let path = tree.root.join(entry[0].as_str()?);
        match &entry[1] {
            Value::Null => fs::create_dir_all(&path).map_err(io)?,
            data => {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent).map_err(io)?;
                }
                let bytes = match data {
                    Value::Str(marker) if marker == "bundled" => fs::read(
                        repository().join("src/akkudoktoreos/data/regular_grid_interpolator.pkl"),
                    )
                    .map_err(io)?,
                    other => other.as_bytes()?.to_vec(),
                };
                fs::write(&path, bytes).map_err(io)?;
            }
        }
    }
    Ok(tree)
}

#[test]
fn load_grid_interpolator_tree() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/gridinterpolator/load_grid_interpolator_tree")?.calls {
        let tree = tree_of(call.arg("files")?)?;
        let fs = Fs::new(&tree.root);
        let source = call.arg("source")?.as_str()?;
        let as_path = call.arg("as_path")?.as_bool()?;
        let outcome = in_folder(&tree.root, || {
            let loaded = if as_path {
                gi::load_grid_interpolator_path(&fs, &PyPath::new(source))
            } else {
                gi::load_grid_interpolator_str(&fs, source.as_bytes())
            };
            loaded.map(|linear| {
                let lengths = linear
                    .grid()
                    .map(|axis| i64::try_from(axis.len()).unwrap_or(-1));
                Value::list(lengths.map(Value::Int))
            })
        })?;
        if call.label.contains("depends on the buffer") {
            // Python's outcome changes with the size of the buffer of the file.
            let class = outcome.as_ref().err().map(PyException::class_name);
            assert_eq!(class, Some("NotImplementedError"), "{:?}", call.label);
            call.skip("an outcome of Python that depends on the buffer, which the port refuses");
            continue;
        }
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}
