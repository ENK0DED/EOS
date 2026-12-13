//! `Runtime::system().files`: `os.path.exists` of the machine.

use eos_commonsettings::runtime::Runtime;

#[test]
fn the_system_file_system_answers_as_os_path_exists() {
    let files = Runtime::system().files;
    let crate_dir = env!("CARGO_MANIFEST_DIR");
    let manifest = format!("{crate_dir}/Cargo.toml");
    // An existing directory and an existing regular file.
    assert!(files.exists(crate_dir));
    assert!(files.exists(&manifest));
    // A child of a regular file: `stat` fails with ENOTDIR, which is "no".
    assert!(!files.exists(&format!("{manifest}/child")));
    assert!(!files.exists(&format!("{crate_dir}/no-such-file")));
}
