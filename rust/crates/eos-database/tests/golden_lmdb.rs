//! Golden tests of `LMDBDatabase`: the scripts of `parity/targets/databaselmdb.py` run
//! in a temporary folder of their own, with the results, the messages and the pages of
//! the data files of the reference.
//!
//! LMDB maps the whole data file (10 GiB with `writemap=True`): the tests take a lock so
//! that one environment is open at a time.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use eos_database::backend::{BackendConfig, DatabaseBackend, KeyBound, Stat};
use eos_database::error::DbResult;
use eos_database::lmdb::version;
use eos_database::lmdbdb::LmdbDatabase;
use eos_database::timestamp::Timestamp;
use eos_parity::{Case, Error, Report, Value as Golden};

/// The marker of the temporary folder in paths and messages.
const ROOT: &str = "<root>";

/// The version of LMDB py-lmdb opens new environments with (`lmdb.version()`).
const PYTHON_LMDB_VERSION: (i64, i64, i64) = (0, 9, 36);

/// The version of LMDB this port builds.
const PORT_LMDB_VERSION: (i64, i64, i64) = (0, 9, 24);

/// The size of an LMDB page here.
const PAGE_SIZE: usize = 4096;

/// One open environment at a time.
static ONE_ENVIRONMENT: Mutex<()> = Mutex::new(());

/// A fresh temporary folder below the target folder of the tests.
fn temporary_folder() -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let root =
        Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("eos-lmdb-{}-{n}", std::process::id()));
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

/// `[size, pages]` of an LMDB data file: its size and its pages up to the last page
/// either meta page names (`mm_last_pg` at byte 136 of a meta page); `None` for a
/// missing file. Reads only those pages, not the sparse rest of the map.
fn mdb_pages(path: &Path) -> Golden {
    use std::io::Read;
    let Ok(meta) = std::fs::metadata(path) else {
        return Golden::Null;
    };
    let Ok(file) = std::fs::File::open(path) else {
        return Golden::Null;
    };
    let mut head = Vec::new();
    if file
        .take(2 * PAGE_SIZE as u64)
        .read_to_end(&mut head)
        .is_err()
    {
        return Golden::Null;
    }
    let mut last = 0u64;
    for page in [0, PAGE_SIZE] {
        if head.len() >= page + 144 {
            let mut word = [0u8; 8];
            word.copy_from_slice(&head[page + 136..page + 144]);
            last = last.max(u64::from_le_bytes(word));
        }
    }
    let mut pages = Vec::new();
    let length = (last + 1) * PAGE_SIZE as u64;
    let read = std::fs::File::open(path).and_then(|f| f.take(length).read_to_end(&mut pages));
    if read.is_err() {
        return Golden::Null;
    }
    Golden::List(vec![
        Golden::Int(i64::try_from(meta.len()).unwrap_or(i64::MAX)),
        Golden::Bytes(pages),
    ])
}

struct Script {
    root: PathBuf,
    root_text: String,
    backend: LmdbDatabase,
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
            "compact" => unit(b.compact()),
            "second_open" => {
                let mut other = LmdbDatabase::new(b.config.clone());
                let opened = other.open(namespace(arg(1)?)?.as_deref());
                let _ = other.close();
                unit(opened)
            }
            "remove" => {
                std::fs::remove_file(self.path(arg(1)?.as_str()?))
                    .map_err(|e| Error::Value(e.to_string()))?;
                Ok(Golden::Null)
            }
            "mdb_file" => Ok(mdb_pages(&self.path(arg(1)?.as_str()?).join("data.mdb"))),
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
                Ok(bytes) => Golden::Bytes(bytes),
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
    let backend = LmdbDatabase::new(BackendConfig {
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
    let _one = ONE_ENVIRONMENT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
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
    replay("database/lmdb/backend/run_script")
}

#[test]
fn run_script_each_of_random_scripts() -> Result<(), Error> {
    replay("database/lmdb/backend/run_script_each")
}

/// The version of LMDB: the recorded one is py-lmdb's, this port builds 0.9.24 of the
/// same stable branch (and never a library of the system).
#[test]
fn lmdb_version_of_the_library() -> Result<(), Error> {
    assert_eq!(version(), PORT_LMDB_VERSION);
    let (major, minor, patch) = PYTHON_LMDB_VERSION;
    let mut report = Report::new();
    for call in &Case::load("database/lmdb/version/lmdb_version")?.calls {
        report.add(call.compare_result(Golden::List(vec![
            Golden::Int(major),
            Golden::Int(minor),
            Golden::Int(patch),
        ])));
    }
    report.finish();
    Ok(())
}

/// LMDB is the bundled static build: no shared `liblmdb` is mapped into the process
/// after an environment opened (`rust/.cargo/config.toml` sets
/// `LIBLMDB_NO_PKG_CONFIG`, so the build script never links a system library).
#[test]
fn lmdb_is_the_bundled_static_build() -> Result<(), Error> {
    let _one = ONE_ENVIRONMENT
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let root = temporary_folder();
    let path = root.join("env").display().to_string();
    let environment = eos_database::lmdb::Environment::open(&path, 1 << 20, 4)
        .map_err(|error| Error::Value(error.message))?;
    let maps =
        std::fs::read_to_string("/proc/self/maps").map_err(|e| Error::Value(e.to_string()))?;
    drop(environment);
    let _ = std::fs::remove_dir_all(&root);
    let shared: Vec<&str> = maps
        .lines()
        .filter(|line| line.contains("liblmdb"))
        .collect();
    assert!(shared.is_empty(), "a shared liblmdb is mapped: {shared:?}");
    assert_eq!(option_env!("LIBLMDB_NO_PKG_CONFIG"), Some("1"));
    Ok(())
}
