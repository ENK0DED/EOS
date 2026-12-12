//! Replays the golden cases of `parity/targets/settingseos.py`: the settings logic of
//! `akkudoktoreos.config.config` without models.

mod child;
#[path = "../../eos-pydantic/tests/common/mod.rs"]
mod common;

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use common::Registry;
use eos_numeric::PyException;
use eos_parity::{Call, Case, Error, Map, Report, Value as Golden};
use eos_pydantic::ext::PathObject;
use eos_pydantic::value::{Dict, EnumClass, EnumKind, Value};
use eos_settings::deep::{self, Deep};
use eos_settings::eosconfig::{self, PathArg};
use eos_settings::settings::{self, InitArgs, Inputs};

/// The temporary working folder of a call, removed when dropped.
struct World {
    root: PathBuf,
    text: String,
    modes: Vec<PathBuf>,
    environ: Vec<(String, String)>,
}

fn io(error: &std::io::Error) -> Error {
    Error::Value(error.to_string())
}

impl World {
    /// The folder with the `folders`, `files`, `links` and `modes` of `call` (those it
    /// has), and its `environ` with `<root>` replaced.
    fn new(call: &Call) -> Result<Self, Error> {
        static COUNT: AtomicUsize = AtomicUsize::new(0);
        let made = std::env::temp_dir().join(format!(
            "eos-settings-eos-{}-{}",
            std::process::id(),
            COUNT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&made).map_err(|e| io(&e))?;
        let root = std::fs::canonicalize(&made).map_err(|e| io(&e))?;
        let text = root.to_string_lossy().into_owned();
        let mut world = Self {
            root,
            text,
            modes: Vec::new(),
            environ: Vec::new(),
        };
        let has = |name: &str| call.arg(name).is_ok();
        if has("folders") {
            for name in call.arg("folders")?.as_list()? {
                std::fs::create_dir_all(world.root.join(name_of(name)?)).map_err(|e| io(&e))?;
            }
        }
        if has("files") {
            for (name, text) in map(call.arg("files")?)?.iter() {
                let path = world.root.join(name);
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|e| io(&e))?;
                }
                std::fs::write(&path, text.as_str()?).map_err(|e| io(&e))?;
            }
        }
        if has("links") {
            for (name, target) in map(call.arg("links")?)?.iter() {
                let target = name_of(target)?;
                let target = replace(target.as_bytes(), b"<root>", world.text.as_bytes());
                std::os::unix::fs::symlink(OsString::from_vec(target), world.root.join(name))
                    .map_err(|e| io(&e))?;
            }
        }
        if has("modes") {
            for (name, mode) in map(call.arg("modes")?)?.iter() {
                let path = world.root.join(name);
                let mode =
                    u32::try_from(mode.as_i64()?).map_err(|e| Error::Value(e.to_string()))?;
                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode))
                    .map_err(|e| io(&e))?;
                world.modes.push(path);
            }
        }
        if has("environ") {
            for pair in call.arg("environ")?.as_list()? {
                let pair = pair.as_list()?;
                world.environ.push((
                    pair[0].as_str()?.to_owned(),
                    world.rooted_in(pair[1].as_str()?),
                ));
            }
        }
        Ok(world)
    }

    /// `text` with `<root>` replaced by the folder.
    fn rooted_in(&self, text: &str) -> String {
        text.replace("<root>", &self.text)
    }

    /// `text` with the folder written as `<root>`.
    fn rooted_out(&self, text: &str) -> String {
        text.replace(&self.text, "<root>")
    }

    fn path(&self, path: &PathObject) -> Golden {
        Golden::List(vec![
            Golden::Str("path".into()),
            Golden::Str("PosixPath".into()),
            Golden::Str(self.rooted_out(&path.text)),
        ])
    }

    /// The recorder's path of a name that is not UTF-8: its bytes with `<root>`.
    fn path_bytes(&self, path: &Path) -> Golden {
        Golden::List(vec![
            Golden::Str("path".into()),
            Golden::Str("PosixPath".into()),
            Golden::Bytes(replace(
                path.as_os_str().as_bytes(),
                self.text.as_bytes(),
                b"<root>",
            )),
        ])
    }

    /// `{"error": [class, message]}` of the recorder, the message with `<root>`.
    fn error(&self, error: &eos_settings::exceptions::Error) -> Golden {
        Golden::map([(
            "error",
            Golden::List(vec![
                Golden::Str(error.class_name().to_owned()),
                Golden::Str(self.rooted_out(&error.to_string())),
            ]),
        )])
    }

    fn cwd(&self) -> &Path {
        &self.root
    }
}

impl Drop for World {
    fn drop(&mut self) {
        for path in &self.modes {
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
        }
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// A folder or link target of the recorder: text, or bytes for a name that is not UTF-8.
fn name_of(value: &Golden) -> Result<&OsStr, Error> {
    match value {
        Golden::Bytes(bytes) => Ok(OsStr::from_bytes(bytes)),
        other => Ok(OsStr::new(other.as_str()?)),
    }
}

/// `text` with each `from` replaced by `to`, as bytes.
fn replace(text: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text[at..].starts_with(from) {
            out.extend_from_slice(to);
            at += from.len();
        } else {
            out.push(text[at]);
            at += 1;
        }
    }
    out
}

fn map(value: &Golden) -> Result<&Map, Error> {
    match value {
        Golden::Map(map) => Ok(map),
        other => Err(Error::Value(format!("not a map: {other:?}"))),
    }
}

fn str_arg<'a>(call: &'a Call, name: &str) -> Result<&'a str, Error> {
    call.arg(name)?.as_str()
}

/// The enums of the target: `Penalties`, a `str` enum of JSON texts.
fn registry() -> &'static Registry {
    static REGISTRY: std::sync::OnceLock<Registry> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        let penalties = EnumClass::new(
            "Penalties",
            EnumKind::StrEnum,
            vec![
                ("TEXT", Value::from(r#"{"a": [1, 2]}"#)),
                ("LONE", Value::from(r#""\ud800""#)),
            ],
        );
        registry.enums.insert("Penalties".to_owned(), penalties);
        registry
    })
}

fn decode(value: &Golden) -> Value {
    common::decode(value, registry())
}

fn dict(value: &Golden) -> Result<Dict, Error> {
    match decode(value) {
        Value::Dict(dict) => Ok(dict),
        other => Err(Error::Value(format!("not a dict: {}", other.repr()))),
    }
}

#[test]
fn get_absolute_path() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/eos/get_absolute_path")?.calls {
        let arg = |name: &str, is_path: &str| -> Result<Option<PathArg>, Error> {
            Ok(match call.arg(name)? {
                Golden::Null => None,
                text if call.arg(is_path)?.as_bool()? => {
                    Some(PathArg::Path(PathObject::new(text.as_str()?, true)))
                }
                text => Some(PathArg::Str(text.as_str()?.to_owned())),
            })
        };
        let base = arg("basepath", "base_is_path")?;
        let sub = arg("subpath", "sub_is_path")?;
        let result = eosconfig::get_absolute_path(base.as_ref(), sub.as_ref());
        report.add(call.compare_result(result.map_or(Golden::Null, |path| {
            Golden::List(vec![
                Golden::Str("path".into()),
                Golden::Str("PosixPath".into()),
                Golden::Str(path.text),
            ])
        })));
    }
    report.finish();
    Ok(())
}

#[test]
fn is_home_assistant_addon() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/eos/is_home_assistant_addon")?.calls {
        let world = World::new(call)?;
        report.add(
            call.compare_result(Golden::Bool(eosconfig::is_home_assistant_addon(
                &world.environ,
            ))),
        );
    }
    report.finish();
    Ok(())
}

#[test]
fn default_data_folder_path() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/eos/default_data_folder_path")?.calls {
        let world = World::new(call)?;
        let user = world.rooted_in(str_arg(call, "user_data_dir")?);
        let path = match eosconfig::default_data_folder_path(&world.environ, &user, world.cwd()) {
            Ok(path) => path,
            // Python's path, not UTF-8: the bytes and whether it is a folder now.
            Err(eos_settings::exceptions::Error::NotUtf8Path(path)) => {
                report.add(call.compare_result(Golden::map([
                    ("path", world.path_bytes(&path)),
                    ("is_dir", Golden::Bool(path.is_dir())),
                ])));
                continue;
            }
            Err(error) => {
                report.add(call.compare_result(world.error(&error)));
                continue;
            }
        };
        let is_dir = if path.text.starts_with(&world.text) {
            Golden::Bool(world.cwd().join(&path.text).is_dir())
        } else {
            Golden::Null
        };
        report.add(call.compare_result(Golden::map([
            ("path", world.path(&path)),
            ("is_dir", is_dir),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn lazy_data_folder_path_settings() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/eos/lazy_data_folder_path_settings")?.calls {
        let world = World::new(call)?;
        let user = world.rooted_in(str_arg(call, "user_data_dir")?);
        let settings = eosconfig::data_folder_path_settings(&world.environ, &user, world.cwd())
            .map_err(|e| Error::Value(e.to_string()))?;
        let path = match settings
            .get_str("general")
            .and_then(|general| match general {
                Value::Dict(general) => general.get_str("data_folder_path"),
                _ => None,
            }) {
            Some(Value::Ext(ext)) => ext.0.as_any().downcast_ref::<PathObject>().cloned(),
            _ => None,
        };
        let Some(path) = path else {
            return Err(Error::Value("no data_folder_path".into()));
        };
        report.add(call.compare_result(Golden::map([(
            "general",
            Golden::map([("data_folder_path", world.path(&path))]),
        )])));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_config_file_path() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/eos/get_config_file_path")?.calls {
        let world = World::new(call)?;
        let user = world.rooted_in(str_arg(call, "user_config_dir")?);
        report.add(
            match eosconfig::get_config_file_path(&world.environ, &user, world.cwd()) {
                Ok((path, exists)) => {
                    call.compare_result(Golden::List(vec![world.path(&path), Golden::Bool(exists)]))
                }
                // Python's path, not UTF-8: the bytes returned, which the lookup of
                // `get_config_file_path_os` must give too, with whether the file exists.
                Err(eos_settings::exceptions::Error::NotUtf8Path(returned)) => {
                    let (path, exists) =
                        eosconfig::get_config_file_path_os(&world.environ, &user, world.cwd())
                            .map_err(|e| Error::Value(e.to_string()))?;
                    if path != returned {
                        return Err(Error::Value(format!(
                            "{}: NotUtf8Path holds {returned:?}, get_config_file_path_os gives \
                             {path:?}",
                            call.label
                        )));
                    }
                    call.compare_result(Golden::List(vec![
                        world.path_bytes(&returned),
                        Golden::Bool(exists),
                    ]))
                }
                Err(error) => call.compare_result(world.error(&error)),
            },
        );
    }
    report.finish();
    Ok(())
}

/// The outcome of `_setup_config_file` or `lazy_config_file_settings`.
fn setup(call: &Call, package_root: Option<&str>) -> Result<Golden, Error> {
    let world = World::new(call)?;
    let user = world.rooted_in(str_arg(call, "user_config_dir")?);
    let temporary = world.rooted_in(str_arg(call, "mkdtemp")?);
    let package_root = package_root.map(|root| world.rooted_in(root));
    let mut mkdtemp = || Ok(temporary.clone());
    let result = eosconfig::setup_config_file(
        &world.environ,
        &user,
        world.cwd(),
        str_arg(call, "version")?,
        package_root.as_deref(),
        &mut mkdtemp,
    );
    let path = match result {
        Ok(path) => path,
        // Python's path, not UTF-8: the bytes, the file written there and its folder.
        Err(eos_settings::exceptions::Error::NotUtf8Path(path)) => {
            let text = std::fs::read_to_string(&path).map_or(Golden::Null, Golden::Str);
            let folder = path.parent().unwrap_or(&path);
            return Ok(match package_root {
                None => Golden::map([
                    ("path", world.path_bytes(&path)),
                    ("text", text),
                    ("folder", world.path_bytes(folder)),
                    ("file", world.path_bytes(&path)),
                ]),
                Some(_) => Golden::map([
                    ("settings", Golden::Map(Map::new())),
                    ("path", world.path_bytes(&path)),
                    ("text", text),
                ]),
            });
        }
        Err(error) => return Ok(world.error(&error)),
    };
    let text = if path.text.starts_with(&world.text) {
        match std::fs::read_to_string(&path.text) {
            Ok(text) => Golden::Str(text),
            Err(_) => Golden::Null,
        }
    } else {
        Golden::Null
    };
    Ok(match package_root {
        None => Golden::map([
            ("path", world.path(&path)),
            ("text", text),
            ("folder", world.path(&eosconfig::parent(&path))),
            ("file", world.path(&path)),
        ]),
        Some(_) => Golden::map([
            ("settings", Golden::Map(Map::new())),
            ("path", world.path(&path)),
            ("text", text),
        ]),
    })
}

#[test]
fn setup_config_file() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/eos/setup_config_file")?.calls {
        report.add(call.compare_result(setup(call, None)?));
    }
    report.finish();
    Ok(())
}

/// The variable that tells the child process of [`setup_config_file_no_space`] that it
/// runs under the file size limit.
const NO_SPACE: &str = "EOS_SETTINGS_NO_FILE_SPACE";

/// `_setup_config_file` with a file size limit of 0 bytes and `SIGXFSZ` ignored, in a child
/// process that `sh` starts with `ulimit -f 0`: creating the file works, writing to it
/// fails with `EFBIG`, and only the error of creating a file names it.
#[test]
fn setup_config_file_no_space() -> Result<(), Error> {
    if std::env::var_os(NO_SPACE).is_none() {
        let exe = std::env::current_exe().map_err(|e| io(&e))?;
        let output = std::process::Command::new("sh")
            .arg("-c")
            .arg("ulimit -f 0 && trap '' XFSZ && exec \"$0\" \"$@\"")
            .arg(exe)
            .args([
                "--exact",
                "setup_config_file_no_space",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(NO_SPACE, "1")
            // Through pipes, which the limit does not cover: the output of the parent can
            // be a file.
            .output()
            .map_err(|e| io(&e))?;
        print!("{}", String::from_utf8_lossy(&output.stdout));
        eprint!("{}", String::from_utf8_lossy(&output.stderr));
        assert!(
            output.status.success(),
            "the child under the file size limit: {}",
            output.status
        );
        return Ok(());
    }
    let mut report = Report::new();
    for call in &Case::load("settings/eos/setup_config_file_no_space")?.calls {
        report.add(call.compare_result(setup(call, None)?));
    }
    report.finish();
    Ok(())
}

#[test]
fn lazy_config_file_settings() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/eos/lazy_config_file_settings")?.calls {
        let root = str_arg(call, "package_root")?;
        report.add(call.compare_result(setup(call, Some(root))?));
    }
    report.finish();
    Ok(())
}

fn loaded(call: &Call) -> Result<Vec<Dict>, Error> {
    call.arg("loaded")?
        .as_list()?
        .get(1..)
        .unwrap_or_default()
        .iter()
        .map(dict)
        .collect()
}

#[test]
fn former_section() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/eos/former_section")?.calls {
        let loaded = loaded(call)?;
        report.add(call.compare_result(Golden::Str(eosconfig::former_section(&loaded).to_owned())));
    }
    report.finish();
    Ok(())
}

#[test]
fn loaded_source() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/eos/loaded_source")?.calls {
        let loaded = loaded(call)?;
        let position = call.arg("position")?.as_usize()?;
        let section = eosconfig::former_section(&loaded);
        let settings = loaded
            .get(position)
            .ok_or_else(|| Error::Value("no source at the position".into()))?;
        report.add(match eosconfig::loaded_source(settings, section) {
            Ok(values) => call.compare_result(common::encode(&Value::Dict(values.into_inner()))),
            Err(error) => call.compare_raised(&error),
        });
    }
    report.finish();
    Ok(())
}

#[test]
fn keep_out_of_config_file() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/eos/keep_out_of_config_file")?.calls {
        let mut config = dict(call.arg("config_data")?)?;
        let unsaved = dict(call.arg("unsaved")?)?;
        let built = decode(call.arg("built")?);
        let file = decode(call.arg("file")?);
        let init = decode(call.arg("init")?);
        let runtime = decode(call.arg("runtime")?);
        eosconfig::keep_out_of_config_file(
            &mut config,
            &unsaved,
            Some(&built),
            Some(&file),
            Some(&init),
            Some(&runtime),
        );
        report.add(call.compare_result(common::encode(&Value::Dict(config))));
    }
    report.finish();
    Ok(())
}

#[test]
fn merge_settings() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/eos/merge_settings")?.calls {
        let settings = decode(call.arg("settings")?);
        let update = decode(call.arg("update")?);
        report.add(match eosconfig::merge_settings(&settings, &update) {
            Ok(merged) => call.compare_result(common::encode(&merged)),
            Err(error) => call.compare_raised(&error),
        });
    }
    report.finish();
    Ok(())
}

#[test]
fn settings_eos_build() -> Result<(), Error> {
    let class = eosconfig::settings_eos_class();
    let mut report = Report::new();
    for call in &Case::load("settings/eos/settings_eos_build")?.calls {
        let world = World::new(call)?;
        let args = InitArgs {
            values: dict(call.arg("init")?)?,
            ..InitArgs::default()
        };
        let inputs = Inputs {
            environ: &world.environ,
            cwd: world.cwd(),
        };
        let built = settings::settings_init_sources(&class, &args, inputs).and_then(
            |(sources, init_kwargs)| {
                settings::settings_build_values(&class, &sources, &init_kwargs)
            },
        );
        report.add(match built {
            Ok(built) => call.compare_result(Golden::map([
                (
                    "states",
                    Golden::List(
                        built
                            .states
                            .iter()
                            .map(|(name, state)| {
                                Golden::List(vec![
                                    Golden::Str(name.clone()),
                                    common::encode(&Value::Dict(deep::clone_dict(state))),
                                ])
                            })
                            .collect(),
                    ),
                ),
                (
                    "values",
                    common::encode(&Value::Dict(deep::clone_dict(&built.values))),
                ),
            ])),
            Err(error) => call.compare_raised(&error),
        });
    }
    report.finish();
    Ok(())
}

#[test]
fn config_eos_sources() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/eos/config_eos_sources")?.calls {
        let sources = eosconfig::config_eos_sources(vec![Dict::new(); 9]);
        report.add(call.compare_result(Golden::List(
            sources.iter().map(|s| Golden::Str(s.name())).collect(),
        )));
    }
    report.finish();
    Ok(())
}

#[test]
fn config_eos_source_values() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("settings/eos/config_eos_source_values")?.calls {
        let loaded: Vec<Dict> = call
            .arg("values")?
            .as_list()?
            .get(1..)
            .unwrap_or_default()
            .iter()
            .map(dict)
            .collect::<Result<_, _>>()?;
        let section = eosconfig::former_section(&loaded);
        let values = loaded
            .iter()
            .map(|settings| eosconfig::loaded_source(settings, section))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| Error::Value(e.to_string()))?;
        let mut result = Vec::new();
        let mut state = Dict::new();
        for source in
            eosconfig::config_eos_sources(values.into_iter().map(Deep::into_inner).collect())
        {
            let settings::Source::Function { name, values } = source else {
                return Err(Error::Value("not a function source".into()));
            };
            result.push(Golden::List(vec![
                Golden::Str(name),
                common::encode(&Value::Dict(deep::clone_dict(&values))),
            ]));
            state = eos_settings::base::deep_update_owned(values.into_inner(), state).into_inner();
        }
        result.push(common::encode(&Value::Dict(state)));
        report.add(call.compare_result(Golden::List(result)));
    }
    report.finish();
    Ok(())
}

/// `{key: {key: ... leaf}}`, `levels` dicts deep.
fn nested(key: &str, levels: usize, leaf: Value) -> Value {
    let mut value = leaf;
    for _ in 0..levels {
        value = Value::Dict(Dict::from_str_pairs(vec![(key.to_owned(), value)]));
    }
    value
}

fn pairs(entries: &[(&str, i64)]) -> Value {
    Value::Dict(Dict::from_str_pairs(
        entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Value::from(*v)))
            .collect(),
    ))
}

/// `_merge_settings` and `_keep_out_of_config_file` of dicts 9000 levels deep, where Python
/// raises `RecursionError` (see `rust/PORTING.md`), complete on a 2 MiB thread with the
/// result they have at a depth Python reaches.
#[test]
fn deep_merges() {
    child::on_small_stack("deep_merges", || -> Result<(), String> {
        const LEVELS: usize = 9000;
        let merged = eosconfig::merge_settings(
            &nested("a", LEVELS, pairs(&[("x", 1), ("y", 1)])),
            &nested("a", LEVELS, pairs(&[("y", 2), ("z", 2)])),
        )
        .map_err(|e| format!("{}: {e}", e.class_name()))?;
        let expected = nested("a", LEVELS, pairs(&[("x", 1), ("y", 2), ("z", 2)]));
        if !deep::eq(&merged, &expected) {
            return Err("merge_settings".into());
        }
        drop(merged);
        let Value::Dict(mut config) = nested("a", LEVELS, pairs(&[("x", 1), ("w", 0)])) else {
            return Err("no dict".into());
        };
        let Value::Dict(unsaved) = nested("a", LEVELS, pairs(&[("x", 1)])) else {
            return Err("no dict".into());
        };
        let built = nested("a", LEVELS, pairs(&[("x", 1), ("w", 0)]));
        let file = nested("a", LEVELS, pairs(&[("x", 2)]));
        eosconfig::keep_out_of_config_file(
            &mut config,
            &unsaved,
            Some(&built),
            Some(&file),
            None,
            None,
        );
        let config = Value::Dict(config);
        let expected = nested("a", LEVELS, pairs(&[("x", 2), ("w", 0)]));
        if !deep::eq(&config, &expected) {
            return Err("keep_out_of_config_file".into());
        }
        for value in [config, Value::Dict(unsaved), built, file, expected] {
            deep::drop_value(value);
        }
        Ok(())
    });
}
