//! Every golden case has a replay: a test of some crate names it.
//!
//! A recorded case that no test loads proves nothing, and nothing else would notice it.
//! The check is by text: the name of each case file below the golden folder must stand as
//! a string literal (`"models/inverter/pack_inverters"`) in a file below the `tests`
//! folder of a crate or in a file `src/**/tests.rs`. So tests write case names out instead of building them.

use std::path::{Path, PathBuf};

/// Returns the files below a folder with the given extension, in a fixed order.
fn files(folder: &Path, extension: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![folder.to_owned()];
    while let Some(folder) = folders.pop() {
        let entries = std::fs::read_dir(&folder)
            .unwrap_or_else(|error| panic!("{} cannot be listed: {error}", folder.display()));
        for entry in entries {
            let path = entry.expect("a folder entry").path();
            if path.is_dir() {
                folders.push(path);
            } else if path.extension().is_some_and(|found| found == extension) {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// Returns the names of the golden cases: the paths below the golden folder without
/// `.json`, with `/` between the parts.
fn case_names(golden: &Path) -> Vec<String> {
    files(golden, "json")
        .iter()
        .map(|path| {
            let relative = path.strip_prefix(golden).expect("below the golden folder");
            let parts: Vec<String> = relative
                .with_extension("")
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .collect();
            parts.join("/")
        })
        .collect()
}

/// Returns the text of all test files of all crates of the workspace.
fn test_sources() -> String {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut text = String::new();
    for entry in std::fs::read_dir(&crates).expect("the crates folder") {
        let folder = entry.expect("a folder entry").path();
        let mut found = Vec::new();
        for part in ["tests", "src"].map(|name| folder.join(name)) {
            if part.is_dir() {
                found.extend(files(&part, "rs"));
            }
        }
        found.retain(|file| {
            file.starts_with(folder.join("tests")) || file.ends_with(Path::new("tests.rs"))
        });
        for file in found {
            // This file names no case.
            if file.ends_with("eos-parity/tests/coverage.rs") {
                continue;
            }
            text.push_str(&std::fs::read_to_string(&file).expect("a test file"));
        }
    }
    text
}

#[test]
fn every_golden_case_is_named_by_a_test() {
    let names = case_names(&eos_parity::golden_dir());
    assert!(!names.is_empty(), "the golden folder holds no case");
    let sources = test_sources();
    let unnamed: Vec<&String> = names
        .iter()
        .filter(|name| !sources.contains(&format!("\"{name}\"")))
        .collect();
    assert!(
        unnamed.is_empty(),
        "{} of {} golden cases are named by no test (a test names a case as a string \
         literal): {unnamed:#?}",
        unnamed.len(),
        names.len()
    );
}

#[test]
fn every_golden_case_loads_and_holds_the_case_of_its_name() {
    for name in case_names(&eos_parity::golden_dir()) {
        let case = eos_parity::Case::inspect(&name).unwrap_or_else(|error| panic!("{error}"));
        assert_eq!(case.name, name);
    }
}
