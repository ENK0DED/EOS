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
    replay_files("heatpump/catalog/read_catalog", |_, _| None)
}

/// The catalog files at the limits of `pyjson::loads` (`rust/PORTING.md`, section
/// `eos-heatpump`, the JSON limits of `eos-coremodel`). A call of the files beyond them
/// whose outcome is the documented refusal of `eos-coremodel` is skipped with its reason;
/// every other call, and these too once `eos-coremodel` reads them, is compared.
#[test]
fn limit_files() {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| {
            replay_files("heatpump/catalog/read_catalog_limits", |label, error| {
                // WAITING (eos-coremodel): `pyjson::loads` reads at most 500 nested
                // containers and cannot hold a lone surrogate in a `String`.
                let deep = ["500", "501", "1000", "1501"]
                    .iter()
                    .any(|depth| label.starts_with(&format!("meta nested {depth}:")));
                match eos_numeric::PyException::class_name(error) {
                    "RecursionError" if deep => Some("pyjson reads at most 500 nested containers"),
                    "LoneSurrogate" if label.contains("lone surrogate") => {
                        Some("a lone surrogate cannot be held in a String")
                    }
                    _ => None,
                }
            })
        })
        .expect("a thread")
        .join()
        .expect("no panic")
        .expect("the case loads");
}

/// Replays the case of catalog files `name`. `waiting` gives the reason to skip a call (by
/// its label) whose Rust error is a refusal of a dependency that the case documents.
fn replay_files(
    name: &str,
    waiting: impl Fn(&str, &eos_heatpump::error::Error) -> Option<&'static str>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let files = CaseFolder::new(call.arg("contents")?.as_list()?)?;
        let preset_id = call.arg("preset_id")?.as_str()?;
        let skip = |error: &eos_heatpump::error::Error| {
            waiting(&call.label, error).inspect(|reason| call.skip(reason))
        };
        let outcome = match call.arg("call")?.as_str()? {
            "list" => {
                let result = list_heat_pump_presets(&files);
                if result.as_ref().err().and_then(skip).is_some() {
                    continue;
                }
                common::compare_outcome(call, result, |ids| names(&ids))
            }
            "get" => {
                let result = get_heat_pump_preset(&files, preset_id);
                if result.as_ref().err().and_then(skip).is_some() {
                    continue;
                }
                common::compare_outcome(call, result, |p| encode(p.instance()))
            }
            _ => {
                let result = read_catalog(&files);
                if result.as_ref().err().and_then(skip).is_some() {
                    continue;
                }
                common::compare_outcome(call, result, |catalog| {
                    Golden::List(
                        catalog
                            .iter()
                            .map(|(key, profile)| {
                                Golden::List(vec![
                                    Golden::Str(key.clone()),
                                    encode(profile.instance()),
                                ])
                            })
                            .collect(),
                    )
                })
            }
        };
        report.add(outcome);
    }
    report.finish();
    Ok(())
}
