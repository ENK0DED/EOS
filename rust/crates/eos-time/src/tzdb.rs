//! Where zone data comes from: `zoneinfo.ZoneInfo(key)` lookup.
//!
//! Python reference: `Lib/zoneinfo/_tzpath.py` (`find_tzfile`, `_validate_tzfile_path`,
//! `TZPATH`) and `Lib/zoneinfo/_common.py:load_tzdata` of CPython 3.13.13.
//!
//! `zoneinfo` searches the directories of `TZPATH` (the environment variable
//! `PYTHONTZPATH`, else the build default `/usr/share/zoneinfo:/usr/lib/zoneinfo:
//! /usr/share/lib/zoneinfo:/etc/zoneinfo`) and only then the Python package
//! `tzdata`. [`TzSource::System`] does the same, with the data of `tzdata` 2026.3
//! (IANA 2026c, the version in `uv.lock`) compiled into the crate as the last step.
//! [`TzSource::Bundled`] uses only the compiled-in data, as Python does after
//! `zoneinfo.reset_tzpath(to=[])`; the golden cases are recorded that way.
//!
//! The `System` route depends on the host, so only unit tests check it (key validation,
//! the directory walk of `available_timezones`). `TZPATH` is read once, on first use
//! (Python: when `zoneinfo` is imported); a relative path in `PYTHONTZPATH` is dropped as
//! in Python, without its `InvalidTZPathWarning`; `reset_tzpath` with other paths is not
//! ported.

use std::collections::{BTreeSet, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

use crate::error::{Kind, PyError, PyResult};
use crate::tzdata_index::{OTHER_FILES, ZONES};
use crate::zoneinfo::ZoneData;

/// The compiled-in TZif files of `tzdata` (see `tools/generate.py`).
static BLOB: &[u8] = include_bytes!("../data/tzdata.bin");

/// Which zone data a lookup uses.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum TzSource {
    /// `TZPATH` of the host first, then the compiled-in `tzdata`: what Python does by default.
    System,
    /// Only the compiled-in `tzdata` 2026.3: Python after `zoneinfo.reset_tzpath(to=[])`.
    Bundled,
}

/// Python's build-time default `TZPATH` (`sysconfig.get_config_var("TZPATH")`).
pub const DEFAULT_TZPATH: &str =
    "/usr/share/zoneinfo:/usr/lib/zoneinfo:/usr/share/lib/zoneinfo:/etc/zoneinfo";

/// `_tzpath.TZPATH`, read once like at import time of `zoneinfo`.
fn tzpath() -> &'static [String] {
    static TZPATH: OnceLock<Vec<String>> = OnceLock::new();
    TZPATH.get_or_init(|| {
        let var = std::env::var("PYTHONTZPATH").unwrap_or_else(|_| DEFAULT_TZPATH.to_owned());
        if var.is_empty() {
            return Vec::new();
        }
        var.split(':')
            .filter(|p| p.starts_with('/'))
            .map(str::to_owned)
            .collect()
    })
}

/// `posixpath.normpath` for a relative path.
pub(crate) fn normpath(path: &str) -> String {
    if path.is_empty() {
        return ".".to_owned();
    }
    let initial_slashes = if path.starts_with("//") && !path.starts_with("///") {
        2
    } else {
        usize::from(path.starts_with('/'))
    };
    let mut comps: Vec<&str> = Vec::new();
    for comp in path.split('/') {
        if comp.is_empty() || comp == "." {
            continue;
        }
        if comp != ".." || (initial_slashes == 0 && comps.is_empty()) || comps.last() == Some(&"..")
        {
            comps.push(comp);
        } else if !comps.is_empty() {
            comps.pop();
        }
    }
    let mut out = "/".repeat(initial_slashes);
    out.push_str(&comps.join("/"));
    if out.is_empty() { ".".to_owned() } else { out }
}

/// `_tzpath._validate_tzfile_path`.
pub(crate) fn validate_key(key: &str) -> PyResult<()> {
    if key.starts_with('/') {
        return Err(PyError::value(format!(
            "ZoneInfo keys may not be absolute paths, got: {key}"
        )));
    }
    let new_path = normpath(key);
    if new_path.chars().count() != key.chars().count() {
        return Err(PyError::value(format!(
            "ZoneInfo keys must be normalized relative paths, got: {key}"
        )));
    }
    let resolved = normpath(&format!("_/{new_path}"));
    if !resolved.starts_with("_/") {
        return Err(PyError::value(format!(
            "ZoneInfo keys must refer to subdirectories of TZPATH, got: {key}"
        )));
    }
    Ok(())
}

/// The bytes of the TZif file `key` of the compiled-in `tzdata` package.
pub(crate) fn bundled_tzif(key: &str) -> Option<&'static [u8]> {
    ZONES
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|&(_, start, len)| &BLOB[start..start + len])
}

/// `_common.load_tzdata`: the file of the `tzdata` package.
fn load_bundled(key: &str) -> PyResult<Arc<ZoneData>> {
    if let Some(&(_, start, len)) = ZONES.iter().find(|(k, _, _)| *k == key) {
        return Ok(Arc::new(ZoneData::from_tzif(&BLOB[start..start + len])?));
    }
    if OTHER_FILES.contains(&key) {
        return Err(PyError::value("Invalid TZif file: magic not found"));
    }
    // `resources.files(package).joinpath(resource).open("rb")`: a package that does not
    // exist is an ImportError (not found), a NUL in the resource of one that does makes
    // `open` raise.
    let (package, resource) = key.rsplit_once('/').unwrap_or(("", key));
    let package_exists = package.is_empty()
        || ZONES
            .iter()
            .any(|(k, _, _)| k.strip_prefix(package).is_some_and(|r| r.starts_with('/')));
    if resource.contains('\0') && package_exists && !package.contains('\0') {
        return Err(PyError::value("embedded null byte"));
    }
    Err(PyError::key(
        Kind::ZoneInfoNotFoundError,
        &format!("No time zone found with key {key}"),
    ))
}

type Cache = Mutex<HashMap<(TzSource, String), Arc<ZoneData>>>;

/// The `ZoneInfo` cache: one instance per key while the process runs.
fn cache() -> &'static Cache {
    static CACHE: OnceLock<Cache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Zone data for `key`: `zoneinfo.ZoneInfo(key)`.
///
/// Raises `ValueError` for invalid keys or files and `ZoneInfoNotFoundError` for unknown keys.
pub fn lookup(source: &TzSource, key: &str) -> PyResult<Arc<ZoneData>> {
    let cache_key = (source.clone(), key.to_owned());
    if let Some(data) = cache().lock().ok().and_then(|c| c.get(&cache_key).cloned()) {
        return Ok(data);
    }
    validate_key(key)?;
    let found = if *source == TzSource::System {
        find_tzfile(tzpath(), key)?
    } else {
        None
    };
    let data = match found {
        Some(d) => d,
        None => load_bundled(key)?,
    };
    // Another thread may have loaded the key meanwhile: the entry already in the cache
    // wins, so every caller gets the one instance (`ZoneInfo(key) is ZoneInfo(key)`).
    if let Ok(mut c) = cache().lock() {
        return Ok(Arc::clone(c.entry(cache_key).or_insert(data)));
    }
    Ok(data)
}

/// `_tzpath.find_tzfile(key)` in `dirs` and `open(path, "rb")` of the first file found.
///
/// # Errors
///
/// The `OSError` of `open` with the path (`PermissionError` for a file that may not be
/// read), the `ValueError` of a file that is no TZif file.
fn find_tzfile(dirs: &[String], key: &str) -> PyResult<Option<Arc<ZoneData>>> {
    for dir in dirs {
        let path = std::path::Path::new(dir).join(key);
        if path.is_file() {
            let bytes = std::fs::read(&path)
                .map_err(|e| crate::pystr::os_error(&e, &path.to_string_lossy()))?;
            return Ok(Some(Arc::new(ZoneData::from_tzif(&bytes)?)));
        }
    }
    Ok(None)
}

/// The zone keys of the compiled-in `tzdata` package (its file `zones`).
pub fn bundled_keys() -> impl Iterator<Item = &'static str> {
    ZONES.iter().map(|(k, _, _)| *k)
}

/// The `os.walk` of `available_timezones` below one `TZPATH` root: every file that starts
/// with `TZif`, without `right/` and `posix/` at the top and without following links to
/// directories.
fn add_tzif_keys(root: &std::path::Path, keys: &mut BTreeSet<String>) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(rel) = path.strip_prefix(root) else {
                continue;
            };
            let key = rel.to_string_lossy().into_owned();
            // os.walk lists a link to a directory with the directories and does not
            // follow it.
            let link = entry.file_type().is_ok_and(|t| t.is_symlink());
            if path.is_dir() {
                if link || (dir == root && (key == "right" || key == "posix")) {
                    continue;
                }
                stack.push(path);
            } else if !keys.contains(&key) {
                let mut magic = [0u8; 4];
                let valid = std::fs::File::open(&path)
                    .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut magic))
                    .is_ok()
                    && &magic == b"TZif";
                if valid {
                    keys.insert(key);
                }
            }
        }
    }
}

/// `zoneinfo.available_timezones()` for the source of the context: the keys of the
/// `tzdata` package and, for [`TzSource::System`], every TZif file below the `TZPATH`
/// directories (without `right/` and `posix/`), less `posixrules`.
pub fn available_timezones() -> Vec<String> {
    let source = crate::context::current().tz_source;
    let mut keys: BTreeSet<String> = bundled_keys().map(str::to_owned).collect();
    if source == TzSource::System {
        for root in tzpath() {
            add_tzif_keys(std::path::Path::new(root), &mut keys);
        }
    }
    keys.remove("posixrules");
    keys.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_validation() {
        assert!(validate_key("Europe/Berlin").is_ok());
        assert_eq!(
            validate_key("/etc/localtime").unwrap_err().message,
            "ZoneInfo keys may not be absolute paths, got: /etc/localtime"
        );
        assert!(
            validate_key("Europe//Berlin")
                .unwrap_err()
                .message
                .contains("normalized")
        );
        assert!(
            validate_key("../x")
                .unwrap_err()
                .message
                .contains("subdirectories")
        );
        assert!(validate_key("").unwrap_err().message.contains("normalized"));
    }

    #[test]
    fn unreadable_file() {
        // ZoneInfo("Blocked") with PYTHONTZPATH=<dir> and the file of mode 000:
        // PermissionError: [Errno 13] Permission denied: '<dir>/Blocked'.
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("eos-time-blocked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("Blocked");
        std::fs::write(&file, bundled_tzif("UTC").unwrap()).unwrap();
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o000)).unwrap();
        let dirs = [dir.to_string_lossy().into_owned()];
        let found = find_tzfile(&dirs, "Blocked");
        // Root reads the file all the same.
        let readable = std::fs::read(&file).is_ok();
        std::fs::remove_dir_all(&dir).unwrap();
        if !readable {
            let err = found.unwrap_err();
            assert_eq!(err.kind, Kind::PermissionError);
            let path = file.to_string_lossy();
            assert_eq!(
                err.message,
                format!("[Errno 13] Permission denied: '{path}'")
            );
        }
    }

    #[test]
    fn walk_skips_directory_links() {
        let root = std::env::temp_dir().join(format!("eos-time-walk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Real")).unwrap();
        std::fs::create_dir_all(root.join("posix")).unwrap();
        std::fs::write(root.join("Real/Test"), b"TZif2").unwrap();
        std::fs::write(root.join("posix/Test"), b"TZif2").unwrap();
        std::fs::write(root.join("Short"), b"TZi").unwrap();
        std::os::unix::fs::symlink(root.join("Real"), root.join("Alias")).unwrap();
        std::os::unix::fs::symlink(root.join("Real/Test"), root.join("Link")).unwrap();
        let mut keys = BTreeSet::new();
        add_tzif_keys(&root, &mut keys);
        std::fs::remove_dir_all(&root).unwrap();
        // Python 3.13 on the same tree: {'Link', 'Real/Test'}.
        assert_eq!(keys.into_iter().collect::<Vec<_>>(), ["Link", "Real/Test"]);
    }

    #[test]
    fn nul_in_key() {
        // zoneinfo.ZoneInfo of these keys in Python 3.13 with tzdata 2026.3.
        for key in ["UTC\0x", "\0", "Europe/\0Berlin"] {
            let e = lookup(&TzSource::Bundled, key).unwrap_err();
            assert_eq!(
                (e.kind, e.message.as_str()),
                (Kind::ValueError, "embedded null byte")
            );
        }
        for key in [
            "Europe\0/Berlin",
            "Europe/Ber\0lin/x",
            "Nope\0/x/y",
            "Nope/x\0",
        ] {
            let e = lookup(&TzSource::Bundled, key).unwrap_err();
            assert_eq!(e.kind, Kind::ZoneInfoNotFoundError, "{key:?}");
        }
    }

    #[test]
    fn bundled_lookup() {
        assert!(lookup(&TzSource::Bundled, "Europe/Berlin").is_ok());
        let err = lookup(&TzSource::Bundled, "Mars/Base").unwrap_err();
        assert_eq!(err.kind, Kind::ZoneInfoNotFoundError);
        assert_eq!(err.message, "'No time zone found with key Mars/Base'");
        assert_eq!(
            lookup(&TzSource::Bundled, "zone.tab").unwrap_err().message,
            "Invalid TZif file: magic not found"
        );
    }
}
