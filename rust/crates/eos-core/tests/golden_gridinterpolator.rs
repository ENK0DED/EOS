//! Replays the golden cases of `configured_grid_interpolator_backend` and of the bundled
//! table loaded by its path (`parity/targets/coregrid.py`). The recorder changes into the
//! repository and passes paths relative to it; here the repository is the working folder
//! of [`Fs`].

use std::path::PathBuf;

use eos_core::gridinterpolator::{self as gi, ConfiguredBackend, SwitchableGridInterpolator};
use eos_core::pathlib::{Fs, PyPath};
use eos_parity::{Call, Case, Error, Report, Value};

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
        let outcome = gi::load_grid_interpolator_path(&fs, &path).and_then(|linear| {
            SwitchableGridInterpolator::new(linear)
                .call(backend, &xi)
                .map_err(gi::LoadError::Table)
        });
        report.add(call.compare_outcome(outcome.as_ref().map(Value::from).map_err(Clone::clone)));
    }
    report.finish();
    Ok(())
}
