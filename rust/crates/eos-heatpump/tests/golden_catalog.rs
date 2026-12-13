//! Replays `parity/golden/heatpump/catalog`: the preset catalog of `devices/heatpump.py`,
//! with the catalog files of the package and with catalog files of the cases.

mod common;

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use common::encode;
use eos_core::pathlib::{Fs, PyPath};
use eos_coremodel::error::PyError;
use eos_heatpump::heatpump::{
    CatalogFiles, PackageFolder, get_heat_pump_preset, list_heat_pump_presets, read_catalog,
};
use eos_parity::{Case, Error, Report, Value as Golden};

/// The package folder `src/akkudoktoreos` of the repository.
fn package() -> PackageFolder {
    let folder = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../src/akkudoktoreos");
    PackageFolder::new(
        Fs::current().expect("a working folder"),
        PyPath::new(folder.as_os_str().as_encoded_bytes()),
    )
}

fn names(identifiers: &[String]) -> Golden {
    Golden::List(identifiers.iter().cloned().map(Golden::Str).collect())
}

#[test]
fn package_presets() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/catalog/list_heat_pump_presets")?.calls {
        report.add(common::compare_outcome(
            call,
            list_heat_pump_presets(&package()),
            |ids| names(&ids),
        ));
    }
    for call in &Case::load("heatpump/catalog/get_heat_pump_preset")?.calls {
        let result = get_heat_pump_preset(&package(), call.arg("preset_id")?.as_str()?);
        report.add(common::compare_outcome(call, result, |p| {
            encode(p.instance())
        }));
    }
    report.finish();
    Ok(())
}

/// The catalog files of a case in a folder of their own, read by [`PackageFolder`]; the
/// absolute folder is `hp-catalog` in the messages, as the recording names it.
struct CaseFolder {
    folder: PathBuf,
    files: PackageFolder,
}

static FOLDERS: AtomicUsize = AtomicUsize::new(0);

impl CaseFolder {
    fn new(contents: &[Golden]) -> Result<Self, Error> {
        let folder = std::env::temp_dir()
            .join(format!(
                "eos-heatpump-catalog-{}-{}",
                std::process::id(),
                FOLDERS.fetch_add(1, Ordering::Relaxed)
            ))
            .join("hp-catalog");
        std::fs::create_dir_all(&folder).expect("a case folder");
        for (name, content) in eos_heatpump::heatpump::catalog::CATALOG_FILES
            .iter()
            .zip(contents)
        {
            let bytes = match content {
                Golden::Null => continue,
                Golden::Bytes(bytes) => bytes.clone(),
                other => other.as_str()?.as_bytes().to_vec(),
            };
            std::fs::write(folder.join(name), bytes).expect("a catalog file");
        }
        let files = PackageFolder::new(
            Fs::current().expect("a working folder"),
            PyPath::new(folder.as_os_str().as_encoded_bytes()),
        );
        Ok(Self { folder, files })
    }
}

impl CatalogFiles for CaseFolder {
    fn read_text(&self, name: &str) -> Result<String, PyError> {
        self.files.read_text(name).map_err(|mut error| {
            error.message = error
                .message
                .replace(&*self.folder.to_string_lossy(), "hp-catalog");
            error
        })
    }
}

impl Drop for CaseFolder {
    fn drop(&mut self) {
        if let Some(parent) = self.folder.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
}

/// The cases of catalog files on a thread of 2 MiB stack: a nesting of 30,000 brackets is
/// a `RecursionError`, not a stack overflow.
#[test]
fn case_files() {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(replay_case_files)
        .expect("a thread")
        .join()
        .expect("no panic")
        .expect("the case loads");
}

fn replay_case_files() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("heatpump/catalog/read_catalog")?.calls {
        let files = CaseFolder::new(call.arg("contents")?.as_list()?)?;
        let preset_id = call.arg("preset_id")?.as_str()?;
        let outcome = match call.arg("call")?.as_str()? {
            "list" => {
                common::compare_outcome(call, list_heat_pump_presets(&files), |ids| names(&ids))
            }
            "get" => common::compare_outcome(call, get_heat_pump_preset(&files, preset_id), |p| {
                encode(p.instance())
            }),
            _ => common::compare_outcome(call, read_catalog(&files), |catalog| {
                Golden::List(
                    catalog
                        .iter()
                        .map(|(key, profile)| {
                            Golden::List(vec![Golden::Str(key.clone()), encode(profile.instance())])
                        })
                        .collect(),
                )
            }),
        };
        report.add(outcome);
    }
    report.finish();
    Ok(())
}
