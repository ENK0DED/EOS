//! Golden tests of `SQLiteDatabase`: the scripts of `parity/targets/databasesqlite.py`
//! run in a temporary folder of their own, with the results, the messages and the bytes
//! of the database files of the reference.
//!
//! The bytes of a file differ in one place, which the test states: bytes 96..100 of the
//! header hold the version of the SQLite library that last wrote the file, 3.50.4 for
//! the reference's Python and 3.54.1 for this port. The test replaces exactly that
//! field of a file this port wrote, after checking it holds 3.54.1.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use eos_database::backend::{BackendConfig, DatabaseBackend, KeyBound, Stat};
use eos_database::error::DbResult;
use eos_database::sqlite3::sqlite_version;
use eos_database::sqlitedb::SqliteDatabase;
use eos_database::timestamp::Timestamp;
use eos_parity::{Case, Error, Report, Value as Golden};

/// The marker of the temporary folder in paths and messages.
const ROOT: &str = "<root>";

/// The version of SQLite of the reference's Python (`sqlite3.sqlite_version`).
const PYTHON_SQLITE_VERSION: &str = "3.50.4";

/// The version of SQLite this port builds.
const PORT_SQLITE_VERSION: &str = "3.54.1";

/// `SQLITE_VERSION_NUMBER` of a version text such as `"3.50.4"`.
fn version_number(version: &str) -> u32 {
    let parts: Vec<u32> = version.split('.').filter_map(|p| p.parse().ok()).collect();
    match parts.as_slice() {
        [major, minor, patch] => major * 1_000_000 + minor * 1000 + patch,
        _ => 0,
    }
}

/// A fresh temporary folder below the target folder of the tests.
fn temporary_folder() -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("eos-sqlite-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).ok();
    root
}

/// Gives the owner every permission below `root`, so it can be removed.
fn make_writable(root: &Path) {
    let mut pending = vec![root.to_path_buf()];
    while let Some(folder) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            let mode = meta.permissions().mode() | 0o700;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode));
            if meta.is_dir() {
                pending.push(path);
            }
        }
    }
}

fn bound(desc: &Golden) -> Result<Option<KeyBound>, Error> {
    Ok(match desc {
        Golden::Null => None,
        Golden::Str(s) if s == "UNBOUND_START" => Some(KeyBound::Sentinel(Timestamp::Start)),
        Golden::Str(s) if s == "UNBOUND_END" => Some(KeyBound::Sentinel(Timestamp::End)),
        other => Some(KeyBound::Key(other.as_bytes()?.to_vec())),
    })
}

fn namespace(desc: &Golden) -> Result<Option<String>, Error> {
    Ok(match desc {
        Golden::Null => None,
        other => Some(other.as_str()?.to_owned()),
    })
}

fn opt_bytes(value: Option<Vec<u8>>) -> Golden {
    value.map_or(Golden::Null, Golden::Bytes)
}

fn stat(value: Stat, root: &str) -> Golden {
    match value {
        Stat::None => Golden::Null,
        Stat::Bool(b) => Golden::Bool(b),
        Stat::Int(i) => Golden::Int(i),
        Stat::Float(f) => Golden::Float(f),
        Stat::Str(s) => Golden::Str(s.replace(root, ROOT)),
        Stat::Map(items) => Golden::List(
            items
                .into_iter()
                .map(|(k, v)| Golden::List(vec![Golden::Str(k), stat(v, root)]))
                .collect(),
        ),
    }
}

/// The bytes of a file as the reference would have written them: the field "version
/// of the last writer" of an SQLite header this port wrote holds Python's version.
fn as_reference_wrote(mut bytes: Vec<u8>) -> Vec<u8> {
    let ours = version_number(PORT_SQLITE_VERSION).to_be_bytes();
    let python = version_number(PYTHON_SQLITE_VERSION).to_be_bytes();
    if bytes.starts_with(b"SQLite format 3\0") && bytes.len() >= 100 && bytes[96..100] == ours {
        bytes[96..100].copy_from_slice(&python);
    }
    bytes
}

struct Script {
    root: PathBuf,
    root_text: String,
    backend: SqliteDatabase,
}

impl Script {
    fn path(&self, relative: &str) -> PathBuf {
        self.root.join(relative)
    }

    fn run_op(&mut self, op: &[Golden]) -> Result<DbResult<Golden>, Error> {
        let name = op[0].as_str()?;
        let arg = |i: usize| -> Result<&Golden, Error> {
            op.get(i)
                .ok_or_else(|| Error::Value(format!("{name}: argument {i}")))
        };
        let unit = |r: DbResult<()>| r.map(|()| Golden::Null);
        let b = &mut self.backend;
        Ok(match name {
            "open" => unit(b.open(namespace(arg(1)?)?.as_deref())),
            "close" => unit(b.close()),
            "flush" => unit(b.flush(namespace(arg(1)?)?.as_deref())),
            "is_open" => Ok(Golden::Bool(b.is_open())),
            "default_namespace" => Ok(b
                .default_namespace
                .clone()
                .map_or(Golden::Null, Golden::Str)),
            "db_file" => Ok(Golden::Str(b.db_file().text())),
            "storage_path" => Ok(Golden::Str(b.storage_py_path().text())),
            "set_metadata" => {
                let data = match arg(1)? {
                    Golden::Null => None,
                    other => Some(other.as_bytes()?.to_vec()),
                };
                unit(b.set_metadata(data.as_deref(), namespace(arg(2)?)?.as_deref()))
            }
            "get_metadata" => b
                .get_metadata(namespace(arg(1)?)?.as_deref())
                .map(opt_bytes),
            "save" => {
                let mut rows = Vec::new();
                for row in arg(1)?.as_list()? {
                    let pair = row.as_list()?;
                    rows.push((pair[0].as_bytes()?.to_vec(), pair[1].as_bytes()?.to_vec()));
                }
                b.save_records(&rows, namespace(arg(2)?)?.as_deref())
                    .map(Golden::Int)
            }
            "delete" => {
                let keys: Vec<Vec<u8>> = arg(1)?
                    .as_list()?
                    .iter()
                    .map(|k| k.as_bytes().map(<[u8]>::to_vec))
                    .collect::<Result<_, _>>()?;
                b.delete_records(&keys, namespace(arg(2)?)?.as_deref())
                    .map(Golden::Int)
            }
            "iterate" => {
                let (start, end) = (bound(arg(1)?)?, bound(arg(2)?)?);
                let ns = namespace(arg(3)?)?;
                let reverse = arg(4)?.as_bool()?;
                b.iterate_records(start.as_ref(), end.as_ref(), ns.as_deref(), reverse)
                    .map(|rows| {
                        Golden::List(
                            rows.into_iter()
                                .map(|(k, v)| {
                                    Golden::List(vec![Golden::Bytes(k), Golden::Bytes(v)])
                                })
                                .collect(),
                        )
                    })
            }
            "count" => {
                let (start, end) = (bound(arg(1)?)?, bound(arg(2)?)?);
                b.count_records(start.as_ref(), end.as_ref(), namespace(arg(3)?)?.as_deref())
                    .map(Golden::Int)
            }
            "range" => b
                .get_key_range(namespace(arg(1)?)?.as_deref())
                .map(|(lo, hi)| Golden::List(vec![opt_bytes(lo), opt_bytes(hi)])),
            "stats" => {
                let root = self.root_text.clone();
                b.get_backend_stats(namespace(arg(1)?)?.as_deref())
                    .map(|stats| stat(Stat::Map(stats), &root))
            }
            "vacuum" => unit(b.vacuum()),
            "folder" => {
                b.config.data_folder_path =
                    PathBuf::from(format!("{}/{}", self.root_text, arg(1)?.as_str()?));
                Ok(Golden::Null)
            }
            "write" => {
                std::fs::write(self.path(arg(1)?.as_str()?), arg(2)?.as_bytes()?)
                    .map_err(|e| Error::Value(e.to_string()))?;
                Ok(Golden::Null)
            }
            "mkdir" => {
                std::fs::create_dir_all(self.path(arg(1)?.as_str()?))
                    .map_err(|e| Error::Value(e.to_string()))?;
                Ok(Golden::Null)
            }
            "chmod" => {
                let mode = u32::try_from(arg(2)?.as_i64()?).unwrap_or(0);
                std::fs::set_permissions(
                    self.path(arg(1)?.as_str()?),
                    std::fs::Permissions::from_mode(mode),
                )
                .map_err(|e| Error::Value(e.to_string()))?;
                Ok(Golden::Null)
            }
            "file" => Ok(match std::fs::read(self.path(arg(1)?.as_str()?)) {
                Ok(bytes) => Golden::Bytes(as_reference_wrote(bytes)),
                Err(_) => Golden::Null,
            }),
            "listdir" => {
                let mut names: Vec<String> = std::fs::read_dir(self.path(arg(1)?.as_str()?))
                    .map_err(|e| Error::Value(e.to_string()))?
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect();
                names.sort();
                Ok(Golden::List(names.into_iter().map(Golden::Str).collect()))
            }
            other => return Err(Error::Value(format!("unknown operation {other}"))),
        })
    }
}

fn run_script(files: &Golden, ops: &Golden) -> Result<Golden, Error> {
    let root = temporary_folder();
    let root_text = root.display().to_string();
    for file in files.as_list()? {
        let pair = file.as_list()?;
        let path = root.join(pair[0].as_str()?);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| Error::Value(e.to_string()))?;
        }
        std::fs::write(&path, pair[1].as_bytes()?).map_err(|e| Error::Value(e.to_string()))?;
    }
    let backend = SqliteDatabase::new(BackendConfig {
        data_folder_path: root.join("data"),
        compression_level: 9,
    });
    let mut script = Script {
        root: root.clone(),
        root_text: root_text.clone(),
        backend,
    };
    let mut out = Vec::new();
    let mut failure = None;
    for op in ops.as_list()? {
        match script.run_op(op.as_list()?) {
            Ok(Ok(value)) => {
                let value = match value {
                    Golden::Str(s) => Golden::Str(s.replace(&root_text, ROOT)),
                    other => other,
                };
                out.push(Golden::map([("value", value)]));
            }
            Ok(Err(error)) => out.push(Golden::map([(
                "error",
                Golden::List(vec![
                    Golden::Str(error.class_name.to_owned()),
                    Golden::Str(error.message.replace(&root_text, ROOT)),
                ]),
            )])),
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    let _ = script.backend.close();
    drop(script);
    make_writable(&root);
    let _ = std::fs::remove_dir_all(&root);
    match failure {
        Some(error) => Err(error),
        None => Ok(Golden::List(out)),
    }
}

fn replay(case: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(case)?.calls {
        let result = run_script(call.arg("files")?, call.arg("ops")?)?;
        report.add(call.compare_result(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn run_script_of_hand_made_scripts() -> Result<(), Error> {
    replay("database/sqlite/backend/run_script")
}

#[test]
fn run_script_each_of_random_scripts() -> Result<(), Error> {
    replay("database/sqlite/backend/run_script_each")
}

/// The one difference of the files: the version of SQLite. The recorded version is
/// Python's; this port builds another, which the header field 96..100 shows.
#[test]
fn sqlite_version_of_the_library() -> Result<(), Error> {
    assert_eq!(sqlite_version(), PORT_SQLITE_VERSION);
    let mut report = Report::new();
    for call in &Case::load("database/sqlite/version/sqlite_version")?.calls {
        report.add(call.compare_result(Golden::Str(PYTHON_SQLITE_VERSION.to_owned())));
    }
    report.finish();
    Ok(())
}

/// A file this port writes holds its own version at bytes 96..100, and nothing of the
/// reference's version: the replacement of the test touches only that field.
#[test]
fn the_version_field_is_the_only_one_replaced() -> Result<(), Error> {
    let root = temporary_folder();
    let mut backend = SqliteDatabase::new(BackendConfig {
        data_folder_path: root.join("data"),
        compression_level: 9,
    });
    let opened = backend.open(None).and_then(|()| {
        backend.save_records(&[(b"k".to_vec(), b"v".to_vec())], None)?;
        backend.close()
    });
    assert!(opened.is_ok(), "{opened:?}");
    let bytes = std::fs::read(root.join("data/db/sqlitedatabase/data.db"))
        .map_err(|e| Error::Value(e.to_string()))?;
    assert_eq!(
        bytes[96..100],
        version_number(PORT_SQLITE_VERSION).to_be_bytes()
    );
    let replaced = as_reference_wrote(bytes.clone());
    let differing: Vec<usize> = (0..bytes.len())
        .filter(|&i| bytes[i] != replaced[i])
        .collect();
    assert!(!differing.is_empty() && differing.iter().all(|i| (96..100).contains(i)));
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}
