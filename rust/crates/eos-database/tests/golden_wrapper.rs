//! Golden tests of `Database` and `DatabaseCommonSettings`: the scripts of
//! `parity/targets/databasewrapper.py` run in a temporary folder of their own, and the
//! settings model is validated, assigned to, dumped and described as in pydantic.

#[path = "../../eos-pydantic/tests/common/mod.rs"]
mod common;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use eos_database::backend::{DatabaseConfig, KeyBound, Stat};
use eos_database::database::{Database, DatabaseEnv};
use eos_database::error::DbResult;
use eos_database::records::Storage;
use eos_database::settings::database_common_settings;
use eos_database::timestamp::Timestamp;
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_time::context::{Clock, Context, Environ, with_context};
use eos_time::tzdb::TzSource;

/// The marker of the temporary folder in paths and messages.
const ROOT: &str = "<root>";

/// A fresh temporary folder below the target folder of the tests.
fn temporary_folder() -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("eos-database-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).ok();
    root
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

/// The folders (with a trailing `/`) and files below `root`, sorted as Python sorts
/// `str`.
fn tree(root: &Path) -> Golden {
    let mut names = Vec::new();
    let mut pending = vec![(root.to_path_buf(), String::new())];
    while let Some((folder, prefix)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                names.push(format!("{prefix}{name}/"));
                pending.push((entry.path(), format!("{prefix}{name}/")));
            } else {
                names.push(format!("{prefix}{name}"));
            }
        }
    }
    names.sort();
    Golden::List(names.into_iter().map(Golden::Str).collect())
}

/// Runs `f` with the clock frozen at `seconds` (`time.time` of the reference).
fn at_time<T>(seconds: f64, f: impl FnOnce() -> T) -> T {
    #[allow(clippy::cast_possible_truncation)]
    let micros = (seconds * 1e6) as i64; // every recorded time is whole microseconds
    let context = Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(micros));
    with_context(context, f)
}

fn rows_golden(rows: Vec<(Vec<u8>, Vec<u8>)>) -> Golden {
    Golden::List(
        rows.into_iter()
            .map(|(k, v)| Golden::List(vec![Golden::Bytes(k), Golden::Bytes(v)]))
            .collect(),
    )
}

struct Script {
    root: PathBuf,
    root_text: String,
    db: Database,
}

impl Script {
    fn run_op(&mut self, op: &[Golden]) -> Result<DbResult<Golden>, Error> {
        let name = op[0].as_str()?;
        let arg = |i: usize| -> Result<&Golden, Error> {
            op.get(i)
                .ok_or_else(|| Error::Value(format!("{name}: argument {i}")))
        };
        let unit = |r: DbResult<()>| r.map(|()| Golden::Null);
        let root_text = self.root_text.clone();
        let db = &mut self.db;
        Ok(match name {
            "provider" => {
                db.config.database.provider = namespace(arg(1)?)?;
                Ok(Golden::Null)
            }
            "level" => {
                db.config.database.compression_level = arg(1)?.as_i64()?;
                Ok(Golden::Null)
            }
            "folder" => {
                db.config.data_folder_path =
                    PathBuf::from(format!("{root_text}/{}", arg(1)?.as_str()?));
                Ok(Golden::Null)
            }
            "write" => {
                std::fs::write(self.root.join(arg(1)?.as_str()?), arg(2)?.as_bytes()?)
                    .map_err(|e| Error::Value(e.to_string()))?;
                Ok(Golden::Null)
            }
            "tree" => Ok(tree(&self.root)),
            "reset" => {
                db.reset_instance();
                Ok(Golden::Null)
            }
            "open" => unit(Database::open(db, namespace(arg(1)?)?.as_deref())),
            "ensure_open" => db
                .ensure_open(namespace(arg(1)?)?.as_deref())
                .map(|backend| Golden::Str(backend.get().provider_id().to_owned())),
            "close" => unit(db.close()),
            "flush" => unit(db.flush(namespace(arg(1)?)?.as_deref())),
            "is_open" => Ok(Golden::Bool(Database::is_open(db))),
            "provider_id" => Ok(Golden::Str(db.provider_id().to_owned())),
            "storage_path" => Ok(Golden::Str(
                db.storage_path_text().replace(&root_text, ROOT),
            )),
            "compression_level" => Ok(Golden::Int(db.compression_level())),
            "compression" => Ok(Golden::Bool(Database::compression(db))),
            "serialize" => {
                let data = arg(1)?.as_bytes()?;
                let seconds = arg(2)?.as_f64()?;
                at_time(seconds, || Database::serialize_data(db, data)).map(Golden::Bytes)
            }
            "deserialize" => Database::deserialize_data(db, arg(1)?.as_bytes()?).map(Golden::Bytes),
            "set_metadata" => {
                let data = match arg(1)? {
                    Golden::Null => None,
                    other => Some(other.as_bytes()?.to_vec()),
                };
                unit(db.set_metadata(data.as_deref(), namespace(arg(2)?)?.as_deref()))
            }
            "get_metadata" => db
                .get_metadata(namespace(arg(1)?)?.as_deref())
                .map(opt_bytes),
            "save" => {
                let mut rows = Vec::new();
                for row in arg(1)?.as_list()? {
                    let pair = row.as_list()?;
                    rows.push((pair[0].as_bytes()?.to_vec(), pair[1].as_bytes()?.to_vec()));
                }
                db.save_records(&rows, namespace(arg(2)?)?.as_deref())
                    .map(Golden::Int)
            }
            "delete" => {
                let keys: Vec<Vec<u8>> = arg(1)?
                    .as_list()?
                    .iter()
                    .map(|k| k.as_bytes().map(<[u8]>::to_vec))
                    .collect::<Result<_, _>>()?;
                db.delete_records(&keys, namespace(arg(2)?)?.as_deref())
                    .map(Golden::Int)
            }
            "iterate" => {
                let (start, end) = (bound(arg(1)?)?, bound(arg(2)?)?);
                let ns = namespace(arg(3)?)?;
                let reverse = arg(4)?.as_bool()?;
                db.iterate_records(start.as_ref(), end.as_ref(), ns.as_deref(), reverse)
                    .map(rows_golden)
            }
            "count" => {
                let (start, end) = (bound(arg(1)?)?, bound(arg(2)?)?);
                db.count_records(start.as_ref(), end.as_ref(), namespace(arg(3)?)?.as_deref())
                    .map(Golden::Int)
            }
            "range" => db
                .get_key_range(namespace(arg(1)?)?.as_deref())
                .map(|(lo, hi)| Golden::List(vec![opt_bytes(lo), opt_bytes(hi)])),
            "stats" => Database::get_backend_stats(db, namespace(arg(1)?)?.as_deref())
                .map(|stats| stat(Stat::Map(stats), &root_text)),
            other => return Err(Error::Value(format!("unknown operation {other}"))),
        })
    }
}

fn run_script(ops: &Golden) -> Result<Golden, Error> {
    let root = temporary_folder();
    let root_text = root.display().to_string();
    let db = Database::new(DatabaseEnv {
        data_folder_path: root.join("data"),
        database: DatabaseConfig::default(),
    });
    let mut script = Script {
        root: root.clone(),
        root_text: root_text.clone(),
        db,
    };
    let mut out = Vec::new();
    let mut failure = None;
    for op in ops.as_list()? {
        match script.run_op(op.as_list()?) {
            Ok(Ok(value)) => out.push(Golden::map([("value", value)])),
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
    let _ = script.db.close();
    drop(script);
    let _ = std::fs::remove_dir_all(&root);
    match failure {
        Some(error) => Err(error),
        None => Ok(Golden::List(out)),
    }
}

fn replay(case: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(case)?.calls {
        let result = run_script(call.arg("ops")?)?;
        report.add(call.compare_result(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn run_script_of_hand_made_scripts() -> Result<(), Error> {
    replay("database/wrapper/database/run_script")
}

#[test]
fn run_script_random_of_random_scripts() -> Result<(), Error> {
    replay("database/wrapper/database/run_script_random")
}

// ---------------------------------------------------------------- settings

fn registry() -> common::Registry {
    let mut registry = common::Registry {
        omit_private: true,
        ..common::Registry::default()
    };
    registry.add(&[database_common_settings()]);
    registry
}

#[test]
fn validate_of_database_common_settings() -> Result<(), Error> {
    common::replay_validate("database/wrapper/settings/validate", &registry())
}

#[test]
fn assign_of_database_common_settings() -> Result<(), Error> {
    common::replay_assign("database/wrapper/settings/assign", &registry())
}

#[test]
fn dump_of_database_common_settings() -> Result<(), Error> {
    common::replay_dump("database/wrapper/settings/dump", &registry())
}

#[test]
fn describe_of_database_common_settings() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("database/wrapper/settings/describe")?.calls {
        let class = registry();
        let class = class.model(common::str_arg(call, "model")?);
        report.add(call.compare_result(common::describe::description(class)));
    }
    report.finish();
    Ok(())
}

/// `database_config` of the defaults is the `DatabaseConfig` of the defaults, and of a
/// validated instance holds its fields.
#[test]
fn database_config_of_settings() -> Result<(), Error> {
    use eos_database::settings::database_config;
    use eos_pydantic::value::{Dict, Value};
    let class = database_common_settings();
    let validate = |pairs: Vec<(String, Value)>| {
        eos_pydantic::model::model_validate(class, &Value::Dict(Dict::from_str_pairs(pairs)), None)
            .map_err(|error| Error::Value(error.to_string()))
    };
    let defaults = validate(Vec::new())?;
    let config = database_config(&defaults).map_err(|error| Error::Value(error.message))?;
    assert_eq!(config, DatabaseConfig::default());
    let set = validate(vec![
        ("provider".to_owned(), Value::from("SQLite")),
        ("keep_duration_h".to_owned(), Value::from(48)),
        ("autosave_interval_sec".to_owned(), Value::None),
    ])?;
    let config = database_config(&set).map_err(|error| Error::Value(error.message))?;
    assert_eq!(config.provider.as_deref(), Some("SQLite"));
    assert_eq!(config.keep_duration_h, Some(48));
    assert_eq!(config.autosave_interval_sec, None);
    Ok(())
}

#[test]
fn disabled_storage_and_a_retired_provider_never_create_files() {
    let root = temporary_folder();
    let mut db = Database::new(DatabaseEnv {
        data_folder_path: root.clone(),
        database: DatabaseConfig::default(),
    });
    for provider in [None, Some("NoDB")] {
        db.config.database.provider = provider.map(str::to_owned);
        assert_eq!(db.save_records(&[(vec![1], vec![2])], None).unwrap(), 0);
        assert_eq!(db.provider_id(), "NoDB");
        assert_eq!(db.count_records(None, None, None).unwrap(), 0);
    }
    db.config.database.provider = Some("LMDB".to_owned());
    let error = db.open(None).unwrap_err();
    assert_eq!(error.class_name, "RuntimeError");
    assert_eq!(error.message, "Invalid database provider 'LMDB'");
    assert_eq!(db.provider_id(), "NoDB");
    std::fs::remove_dir(root).expect("no storage created");
}
