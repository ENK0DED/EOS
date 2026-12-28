//! The settings logic of `src/akkudoktoreos/config/config.py` that needs no other package of
//! EOS: paths of the data folder and the configuration file, the sources of `SettingsEOS`
//! and `ConfigEOS` in their order, the planning values of a former optimizer section
//! (`former_planning_values` of `optimization/optimization.py`), and the merging of
//! settings.
//!
//! The environment, the working directory, the directories `platformdirs` returns
//! (`user_data_dir`, `user_config_dir`) and the version are inputs. The functions create
//! folders and files as the reference does.
//!
//! Not here (other packages, see `rust/PORTING.md`): `GeneralSettings` and the other model
//! declarations (`config.py:255-399`, `401-612`: dates, devices, optimization), `ConfigEOS`
//! as a singleton with its file life cycle (`config.py:615-1754` apart from the functions
//! below), `configmigrate.py`.

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use eos_pydantic::ext::PathObject;
use eos_pydantic::schema::{Config, Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::{Dict, EnumKind, Value, py_eq};

use crate::deep::{self, Deep};
use crate::exceptions::{Error, PyError};
use crate::settings::{BuiltinSources, CustomiseFn, SettingsClass, Source};

/// `ConfigEOS.APP_NAME`.
pub const APP_NAME: &str = "net.akkudoktor.eos";
/// `ConfigEOS.APP_AUTHOR`.
pub const APP_AUTHOR: &str = "akkudoktor";
/// `ConfigEOS.EOS_DIR`.
pub const EOS_DIR: &str = "EOS_DIR";
/// `ConfigEOS.EOS_DATA_DIR`.
pub const EOS_DATA_DIR: &str = "EOS_DATA_DIR";
/// `ConfigEOS.EOS_CONFIG_DIR`.
pub const EOS_CONFIG_DIR: &str = "EOS_CONFIG_DIR";
/// `ConfigEOS.CONFIG_FILE_NAME`.
pub const CONFIG_FILE_NAME: &str = "EOS.config.json";

/// The fields of `SettingsEOS` (`config.py:407-473`) by name. Their annotations
/// (`Optional[GeneralSettings]` and so on) wait for the packages that declare the models;
/// the sources of `SettingsEOS` read only the names.
pub const SETTINGS_EOS_FIELDS: [&str; 21] = [
    "general",
    "cache",
    "database",
    "ems",
    "logging",
    "devices",
    "thermal",
    "measurement",
    "optimization",
    "prediction",
    "presence",
    "elecfee",
    "elecprice",
    "feedintariff",
    "load",
    "pvforecast",
    "weather",
    "server",
    "utils",
    "adapter",
    "eosdash",
];

/// The sources of `ConfigEOS.settings_customise_sources` in priority order: the `__name__`
/// of each (`functools.wraps` keeps that of the lazy function) and the name it is
/// remembered under in `_source_settings` (`config.py:1045-1061`).
pub const CONFIG_EOS_SOURCES: [(&str, Option<&str>); 9] = [
    ("lazy_config_cli_settings", Some("cli")),
    ("lazy_runtime_settings", None),
    ("lazy_env_settings", Some("env")),
    ("lazy_dotenv_settings", Some("dotenv")),
    ("lazy_config_file_settings", None),
    ("lazy_file_settings", Some("file")),
    ("lazy_init_settings", Some("init")),
    ("lazy_data_folder_path_settings", None),
    ("lazy_file_secret_settings", Some("secrets")),
];

/// `os.getenv(name)`.
fn getenv<'a>(environ: &'a [(String, String)], name: &str) -> Option<&'a str> {
    environ
        .iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.as_str())
}

/// `configabc.py:is_home_assistant_addon`.
#[must_use]
pub fn is_home_assistant_addon(environ: &[(String, String)]) -> bool {
    getenv(environ, "HASSIO_TOKEN").is_some() || getenv(environ, "SUPERVISOR_TOKEN").is_some()
}

/// An argument that is a `str` or a `Path`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PathArg {
    /// A `str`.
    Str(String),
    /// A `Path`.
    Path(PathObject),
}

fn path_of(arg: &PathArg) -> PathObject {
    match arg {
        PathArg::Str(text) => PathObject::new(text, true),
        PathArg::Path(path) => path.clone(),
    }
}

/// `base.joinpath(sub)` of a relative `sub`.
fn join(base: &PathObject, sub: &PathObject) -> PathObject {
    let text = if base.text.ends_with('/') {
        format!("{}{}", base.text, sub.text)
    } else {
        format!("{}/{}", base.text, sub.text)
    };
    PathObject::new(&text, base.concrete)
}

/// `config.py:get_absolute_path(basepath, subpath)`.
#[must_use]
pub fn get_absolute_path(
    basepath: Option<&PathArg>,
    subpath: Option<&PathArg>,
) -> Option<PathObject> {
    let base = basepath.map(path_of);
    let Some(subpath) = subpath else {
        return base;
    };
    let sub = path_of(subpath);
    if sub.text.starts_with('/') {
        return Some(sub);
    }
    base.map(|base| join(&base, &sub))
}

/// `os.path.realpath(path)` of Python 3.13 (not strict), `Path.resolve()`: symbolic links
/// on the file system resolved, `..` taken lexically after them, a relative path counted
/// from `cwd`. Every `OSError` of `os.lstat` and `os.readlink` counts as "no link". The
/// names are bytes throughout, as Python's `str` with surrogates (`surrogateescape`) is:
/// a link target that is not UTF-8 stays what it is.
///
/// # Errors
///
/// `ValueError: lstat: embedded null character in path` for a NUL in `path`: `os.lstat`
/// raises it for the part that holds it, and every part that is not empty, `.` or `..`
/// reaches `os.lstat`.
pub fn realpath(path: &str, cwd: &Path) -> Result<PathBuf, Error> {
    if path.contains('\0') {
        return Err(PyError::new("ValueError", "lstat: embedded null character in path").into());
    }
    let parts_of = |text: &[u8]| -> Vec<Option<Vec<u8>>> {
        text.split(|&b| b == b'/')
            .rev()
            .map(|p| Some(p.to_vec()))
            .collect()
    };
    let mut rest = parts_of(path.as_bytes());
    let mut part_count = rest.len();
    let mut resolved: Vec<u8> = if path.starts_with('/') {
        b"/".to_vec()
    } else {
        cwd.as_os_str().as_bytes().to_vec()
    };
    let mut seen: Vec<(Vec<u8>, Option<Vec<u8>>)> = Vec::new();
    while part_count > 0 {
        let Some(name) = rest.pop() else { break };
        let Some(name) = name else {
            if let Some(Some(link)) = rest.pop() {
                match seen.iter_mut().find(|(p, _)| *p == link) {
                    Some(entry) => entry.1 = Some(resolved.clone()),
                    None => seen.push((link, Some(resolved.clone()))),
                }
            }
            continue;
        };
        part_count -= 1;
        if name.is_empty() || name == b"." {
            continue;
        }
        if name == b".." {
            resolved = match resolved.iter().rposition(|&b| b == b'/') {
                Some(0) | None => b"/".to_vec(),
                Some(at) => resolved[..at].to_vec(),
            };
            continue;
        }
        let mut newpath = resolved.clone();
        if newpath != b"/" {
            newpath.push(b'/');
        }
        newpath.extend_from_slice(&name);
        let on_disk = Path::new(OsStr::from_bytes(&newpath));
        let Ok(meta) = std::fs::symlink_metadata(on_disk) else {
            resolved = newpath;
            continue;
        };
        if !meta.file_type().is_symlink() {
            resolved = newpath;
            continue;
        }
        if let Some((_, cached)) = seen.iter().find(|(p, _)| *p == newpath) {
            match cached {
                Some(target) => resolved = target.clone(),
                None => resolved = newpath,
            }
            continue;
        }
        let Ok(target) = std::fs::read_link(on_disk) else {
            resolved = newpath;
            continue;
        };
        let target = target.into_os_string().into_vec();
        if target.starts_with(b"/") {
            resolved = b"/".to_vec();
        }
        seen.push((newpath.clone(), None));
        rest.push(Some(newpath));
        rest.push(None);
        let parts = parts_of(&target);
        part_count += parts.len();
        rest.extend(parts);
    }
    Ok(PathBuf::from(OsString::from_vec(resolved)))
}

/// `Path(text).resolve()`.
///
/// # Errors
///
/// As [`realpath`].
pub fn resolve(path: &PathObject, cwd: &Path) -> Result<PathBuf, Error> {
    realpath(&path.text, cwd)
}

fn on_disk(path: &PathObject, cwd: &Path) -> PathBuf {
    crate::fs::on_disk(cwd, Path::new(&path.text)).into_owned()
}

/// `path.mkdir(parents=True, exist_ok=True)` of the folder at `path` (relative to the
/// working directory): whether it is a folder afterwards.
fn mkdir_parents(path: &Path) -> bool {
    std::fs::create_dir_all(path).is_ok()
}

/// `config.py:default_data_folder_path()`: `/data` for the Home Assistant add-on, else
/// the first of `EOS_DATA_DIR`, `EOS_DIR` and the platform's `user_data_dir` that can be
/// created, else the working directory.
///
/// # Errors
///
/// `UnboundLocalError` where `Path(env_dir).resolve()` raises (a NUL in the variable)
/// before `data_dir` was ever bound: the `except` clause names `data_dir` in its warning.
/// `os.environ` cannot hold a NUL, so Python never gets there.
pub fn default_data_folder_path(
    environ: &[(String, String)],
    user_data_dir: &str,
    cwd: &Path,
) -> Result<PathObject, Error> {
    if is_home_assistant_addon(environ) {
        return Ok(PathObject::new("/data", true));
    }
    let mut bound = false;
    for name in [EOS_DATA_DIR, EOS_DIR] {
        if let Some(dir) = getenv(environ, name).filter(|d| !d.is_empty()) {
            match resolve(&PathObject::new(dir, true), cwd) {
                Ok(data_dir) => {
                    bound = true;
                    if mkdir_parents(&data_dir) {
                        return crate::fs::path_object(&data_dir);
                    }
                }
                Err(_) if bound => {}
                Err(_) => {
                    return Err(PyError::new(
                        "UnboundLocalError",
                        "cannot access local variable 'data_dir' where it is not associated \
                         with a value",
                    )
                    .into());
                }
            }
        }
    }
    let data_dir = PathObject::new(user_data_dir, true);
    if mkdir_parents(&on_disk(&data_dir, cwd)) {
        return Ok(data_dir);
    }
    crate::fs::path_object(cwd)
}

/// `ConfigEOS._get_config_file_path()`: the first configuration file found, or the
/// path of a new one in the first directory, and whether it exists. An absolute
/// `EOS_CONFIG_DIR` that does not exist is the folder of a new file, which the caller
/// creates; so is a missing `user_config_dir` where the user may create it.
///
/// `Path.exists()` raises every error but "not there" (`pathlib` 3.13), in the order
/// Python checks: the folders, then the files in them.
///
/// # Errors
///
/// The `ValueError` of `Path.resolve()` for a NUL in a folder name, the `OSError` of
/// `Path.exists()` (`PermissionError` of a folder that cannot be searched, `[Errno 36]
/// File name too long`), `IndexError` if not even the working directory exists,
/// [`Error::NotUtf8Path`] where the path returned is not UTF-8.
pub fn get_config_file_path(
    environ: &[(String, String)],
    user_config_dir: &str,
    cwd: &Path,
) -> Result<(PathObject, bool), Error> {
    let (file, exists) = get_config_file_path_os(environ, user_config_dir, cwd)?;
    Ok((crate::fs::path_object(&file)?, exists))
}

/// [`get_config_file_path`] with the path as bytes, also where it is not UTF-8.
///
/// # Errors
///
/// As [`get_config_file_path`], without [`Error::NotUtf8Path`].
pub fn get_config_file_path_os(
    environ: &[(String, String)],
    user_config_dir: &str,
    cwd: &Path,
) -> Result<(PathBuf, bool), Error> {
    let exists = |path: &Path| crate::fs::exists(&crate::fs::on_disk(cwd, path), path.as_os_str());
    if is_home_assistant_addon(environ) {
        let file = PathBuf::from(format!("/data/config/{CONFIG_FILE_NAME}"));
        let found = exists(&file)?;
        return Ok((file, found));
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    // The folder explicitly set by EOS_CONFIG_DIR that has yet to be created.
    let mut missing: Option<PathBuf> = None;
    let config_dir = getenv(environ, EOS_CONFIG_DIR).filter(|d| !d.is_empty());
    if let Some(name) = config_dir {
        let dir = resolve(&PathObject::new(name, true), cwd)?;
        if exists(&dir)? {
            dirs.push(dir);
        } else if name.starts_with('/') {
            missing = Some(dir);
        }
    }
    let eos_dir = getenv(environ, EOS_DIR).filter(|d| !d.is_empty());
    if let (Some(eos_dir), Some(config_dir)) = (eos_dir, config_dir)
        && let Some(dir) = get_absolute_path(
            Some(&PathArg::Str(eos_dir.to_owned())),
            Some(&PathArg::Str(config_dir.to_owned())),
        )
    {
        let dir = resolve(&dir, cwd)?;
        if exists(&dir)? {
            dirs.push(dir);
        }
    }
    if let Some(dir) = eos_dir {
        let dir = resolve(&PathObject::new(dir, true), cwd)?;
        if exists(&dir)? {
            dirs.push(dir);
        }
    }
    let user = resolve(&PathObject::new(user_config_dir, true), cwd)?;
    // Not there, so it holds no file, but EOS may create it.
    let mut new_user = None;
    if exists(&user)? {
        dirs.push(user);
    } else if dirs.is_empty() {
        new_user = Some(user);
    }
    let here = cwd.to_path_buf();
    if exists(&here)? {
        dirs.push(here);
    }
    for dir in &dirs {
        let file = dir.join(CONFIG_FILE_NAME);
        if exists(&file)? {
            return Ok((file, true));
        }
    }
    if missing.is_none()
        && let Some(user) = new_user
    {
        // EOS creates it with the configuration file, unless the user has no home directory.
        for parent in user.ancestors().skip(1) {
            if exists(parent)? {
                if is_writable(&crate::fs::on_disk(cwd, parent)) {
                    missing = Some(user);
                }
                break;
            }
        }
    }
    let Some(folder) = missing.as_ref().or(dirs.first()) else {
        return Err(PyError::new("IndexError", "list index out of range").into());
    };
    Ok((folder.join(CONFIG_FILE_NAME), false))
}

/// `os.access(path, os.W_OK)` of an existing path, asked of the system by the operation: a
/// file created in a folder and removed again, a file opened to be written.
fn is_writable(path: &Path) -> bool {
    let mut options = std::fs::OpenOptions::new();
    options.write(true);
    if !path.is_dir() {
        return crate::fs::open_regular(&mut options, path).is_ok();
    }
    let probe = path.join(format!(".eos-{}", std::process::id()));
    options.create_new(true).open(&probe).is_ok() && std::fs::remove_file(&probe).is_ok()
}

/// `open(path, "w")` of a new configuration file. Only its owner may read it, as it holds
/// credentials later.
fn new_config(path: &Path) -> std::io::Result<std::fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).mode(0o600);
    let file = crate::fs::open_regular(&mut options, path)?;
    file.set_len(0)?;
    Ok(file)
}

/// The content of a new configuration file (`config.py:833`, `1557`).
#[must_use]
pub fn config_minimum_content(version: &str) -> String {
    format!("{{ \"general\": {{ \"version\": \"{version}\" }} }}")
}

/// `ConfigEOS._setup_config_file()` and the file part of `lazy_config_file_settings`: the
/// configuration file, created with the minimum content where none exists. Where it
/// cannot be created, the file goes into the folder `mkdtemp` returns
/// (`tempfile.mkdtemp()`, whose random name is the caller's).
///
/// `package_root` is `ConfigEOS.package_root_path` for `lazy_config_file_settings`, which
/// never writes into the package, and `None` for `_setup_config_file`, which has no such
/// check.
///
/// # Errors
///
/// `RuntimeError` for a new file below the package root, the errors of the lookup
/// ([`get_config_file_path`]), and the `OSError` of writing into the temporary folder
/// with its errno (`NotADirectoryError` where `mkdtemp` named a file).
pub fn setup_config_file(
    environ: &[(String, String)],
    user_config_dir: &str,
    cwd: &Path,
    version: &str,
    package_root: Option<&str>,
    mkdtemp: &mut dyn FnMut() -> Result<String, Error>,
) -> Result<PathObject, Error> {
    let (file, exists) = get_config_file_path_os(environ, user_config_dir, cwd)?;
    if exists {
        return crate::fs::path_object(&file);
    }
    if let Some(root) = package_root
        && is_relative_to(file.as_os_str().as_bytes(), root)
    {
        return Err(PyError::new(
            "RuntimeError",
            format!(
                "Could not create minimum config file. Config file path '{}' is within \
                 package root '{}'",
                crate::fs::path_object(&file)?.text,
                PathObject::new(root, true).text
            ),
        )
        .into());
    }
    let content = config_minimum_content(version);
    let on_disk_file = crate::fs::on_disk(cwd, &file);
    let written = on_disk_file
        .parent()
        .is_none_or(|folder| std::fs::create_dir_all(folder).is_ok())
        && new_config(&on_disk_file)
            .and_then(|mut file| file.write_all(content.as_bytes()))
            .is_ok();
    if written {
        return crate::fs::path_object(&file);
    }
    let temp = PathObject::new(&mkdtemp()?, true);
    let file = join(&temp, &PathObject::new(CONFIG_FILE_NAME, true));
    // `Path.write_text`: `open` names the file in its error, `write` and `close` do not.
    new_config(&on_disk(&file, cwd))
        .map_err(|e| crate::json::os_error(&e, &file.text))?
        .write_all(content.as_bytes())
        .map_err(|e| crate::fs::os_error_unnamed(&e))?;
    Ok(file)
}

/// `path.parent`.
#[must_use]
pub fn parent(path: &PathObject) -> PathObject {
    match path.text.rfind('/') {
        Some(0) => PathObject::new("/", path.concrete),
        Some(at) if path.text.starts_with("//") && at == 1 => PathObject::new("//", path.concrete),
        Some(at) => PathObject::new(&path.text[..at], path.concrete),
        None => PathObject::new(".", path.concrete),
    }
}

/// `PurePath(path).is_relative_to(root)` of a resolved `path` (no `//`, `.` or trailing
/// `/`), its name as bytes.
fn is_relative_to(path: &[u8], root: &str) -> bool {
    let root = PathObject::new(root, true).text;
    if root == "/" {
        return path.starts_with(b"/");
    }
    let root = root.as_bytes();
    path == root || (path.starts_with(root) && path.get(root.len()) == Some(&b'/'))
}

/// `lazy_data_folder_path_settings()`.
///
/// # Errors
///
/// As [`default_data_folder_path`].
pub fn data_folder_path_settings(
    environ: &[(String, String)],
    user_data_dir: &str,
    cwd: &Path,
) -> Result<Dict, Error> {
    let path = default_data_folder_path(environ, user_data_dir, cwd)?;
    Ok(Dict::from_str_pairs(vec![(
        "general".into(),
        Value::Dict(Dict::from_str_pairs(vec![(
            "data_folder_path".into(),
            path.value(),
        )])),
    )]))
}

/// `former_section()` of `ConfigEOS.settings_customise_sources`: the former section of the
/// optimizer that the source with the highest priority names.
#[must_use]
pub fn former_section(loaded: &[Dict]) -> &'static str {
    for settings in loaded {
        if let Some(Value::Dict(optimization)) = settings.get_str("optimization")
            && let Some(algorithm) = optimization.get_str("algorithm")
        {
            return if py_eq(algorithm, &Value::Str("GENETIC0".into())) {
                "genetic0"
            } else {
                "genetic"
            };
        }
    }
    "genetic"
}

/// `optimization.py:FORMER_PLANNING_FIELDS`: the fields of a former optimizer section
/// that still plan, in their order.
pub const FORMER_PLANNING_FIELDS: [&str; 8] = [
    "interval_sec",
    "horizon_hours",
    "tail_horizon_hours",
    "measurement_max_age_seconds",
    "terminal_value_mode",
    "terminal_value_euro_per_kwh",
    "terminal_value_window_hours",
    "penalties",
];

/// `optimization.py:former_planning_values(section, former)`: the planning fields
/// `former` holds, in the order of [`FORMER_PLANNING_FIELDS`]; `genetic0` without
/// `horizon_hours`, and `penalties` given as text decoded with `json.loads`.
///
/// # Errors
///
/// What `json.loads` raises for the text of `penalties` (`JSONDecodeError`,
/// `RecursionError`, a lone surrogate), `NotPorted` for a member of a `str` enum whose
/// value is no `str`.
pub fn former_planning_values(section: &str, former: &Dict) -> Result<Deep<Dict>, Error> {
    planning_values(section, former, false)
}

/// [`former_planning_values`]; with `penalties_replaced` (a value above replaces them), a
/// decoded `penalties` that holds a lone surrogate takes its place as `None`.
fn planning_values(
    section: &str,
    former: &Dict,
    penalties_replaced: bool,
) -> Result<Deep<Dict>, Error> {
    // `json.loads` raises its syntax errors before a lone surrogate counts.
    let decode = |text: &str| match crate::pyjson::loads(text) {
        Err(crate::pyjson::JsonError::LoneSurrogate) if penalties_replaced => Ok(Value::None),
        other => other,
    };
    let mut pairs = Vec::new();
    for name in FORMER_PLANNING_FIELDS {
        if section == "genetic0" && name == "horizon_hours" {
            continue;
        }
        let key = Value::Str(name.to_owned());
        let Some(value) = former.get(&key) else {
            continue;
        };
        let value = match value {
            Value::Str(text) if name == "penalties" => decode(text)?,
            Value::Enum(member)
                if name == "penalties"
                    && matches!(member.class.kind, EnumKind::StrEnum | EnumKind::StrMixin) =>
            {
                match member.value() {
                    Value::Str(text) => decode(text)?,
                    _ => {
                        return Err(Error::NotPorted(
                            "json.loads of a str enum member whose value is no str",
                        ));
                    }
                }
            }
            value => value.clone(),
        };
        pairs.push((key, value));
    }
    Ok(Deep::new(deep::dict_of(pairs)))
}

/// `loaded(position)()` of `ConfigEOS.settings_customise_sources`: the settings of a
/// source; where its `optimization` holds the former section `section` as a dict, the
/// planning values of that section ([`former_planning_values`]) go first into a new
/// `optimization`, and the values of `optimization` follow, replacing those of the same
/// name: `{**settings, "optimization": {**moved, **optimization}}`. Where `optimization`
/// holds `penalties` itself, the decoded `penalties` of the section only keep the place of
/// the key, so one that holds a lone surrogate is no error.
///
/// # Errors
///
/// As [`former_planning_values`].
pub fn loaded_source(settings: &Dict, section: &str) -> Result<Deep<Dict>, Error> {
    let Some(Value::Dict(optimization)) = settings.get_str("optimization") else {
        return Ok(Deep::new(settings.clone()));
    };
    let Some(Value::Dict(former)) = optimization.get_str(section) else {
        return Ok(Deep::new(settings.clone()));
    };
    let replaced = optimization
        .get(&Value::Str("penalties".to_owned()))
        .is_some();
    let mut moved = planning_values(section, former, replaced)?;
    for (key, value) in optimization.iter() {
        deep::insert(&mut moved, key.clone(), value.clone());
    }
    let mut loaded = Deep::new(settings.clone());
    let name = Value::Str("optimization".to_owned());
    if let Some(slot) = loaded.get_mut(&name) {
        deep::drop_value(std::mem::replace(slot, Value::Dict(moved.into_inner())));
    }
    Ok(loaded)
}

/// `SettingsEOS.settings_customise_sources`: the init values only.
#[must_use]
pub fn settings_eos_customise() -> CustomiseFn {
    std::sync::Arc::new(|_class: &SettingsClass, builtin: BuiltinSources, _inputs| {
        Ok(vec![builtin.init])
    })
}

/// `SettingsEOS` as far as its sources see it: the field names with `Any` in place of the
/// annotations that wait for other packages, the default `None`, and the config of
/// `config.py:475-480` (`env_nested_delimiter="__"`, `nested_model_default_partial_update`,
/// `env_prefix="EOS_"`).
#[must_use]
pub fn settings_eos_class() -> SettingsClass {
    let mut builder = ModelBuilder::new("SettingsEOS").config(Config {
        ..crate::config::base_settings_model_config()
    });
    for name in SETTINGS_EOS_FIELDS {
        builder = builder.field(name, Type::Any, Field::default(Value::None));
    }
    let model: std::sync::Arc<ModelClass> = builder.build();
    SettingsClass {
        model,
        config: crate::config::SettingsConfig {
            env_nested_delimiter: Some("__".into()),
            nested_model_default_partial_update: true,
            env_prefix: "EOS_".into(),
            ..crate::config::SettingsConfig::default()
        },
        customise: Some(settings_eos_customise()),
    }
}

/// The sources of a `ConfigEOS` build in their order, the values of each given by the
/// caller (`ConfigEOS.settings_customise_sources` evaluates the lazy functions itself).
#[must_use]
pub fn config_eos_sources(values: Vec<Dict>) -> Vec<Source> {
    CONFIG_EOS_SOURCES
        .iter()
        .zip(values)
        .map(|((name, _), values)| Source::Function {
            name: (*name).to_owned(),
            values: Deep::new(values),
        })
        .collect()
}

/// `config.py:_merge_settings(settings, update)`: an update merged into the runtime
/// settings like `deep_merge`, dicts into dicts.
///
/// # Errors
///
/// `NotPorted` for a model in the settings: merging into a `SettingsBaseModel` needs
/// `core/pydantic.py:merge_models` and its `model_dump`, which `eos-coremodel` ports.
pub fn merge_settings(settings: &Value, update: &Value) -> Result<Deep<Value>, Error> {
    const MODEL: &str = "merging into a SettingsBaseModel (core/pydantic.py:merge_models)";
    match (settings, update) {
        (Value::Model(_), Value::Dict(_)) => Err(Error::NotPorted(MODEL)),
        (Value::Dict(settings), Value::Dict(update)) => {
            deep::update(settings.clone(), update.clone(), deep::Update::Settings)
                .map(|merged| Deep::new(Value::Dict(merged)))
                .map_err(|deep::DictOverModel| Error::NotPorted(MODEL))
        }
        _ => Ok(Deep::new(update.clone())),
    }
}

fn child<'a>(node: Option<&'a Value>, key: &Value) -> Option<&'a Value> {
    match node {
        Some(Value::Dict(dict)) => dict.get(key),
        _ => None,
    }
}

/// A level of [`keep_out_of_config_file`]: the dict of the configuration to save there,
/// the rest of the unsaved settings, the other sources at the same level, and where the
/// node goes in the level above.
struct KeepOut<'a> {
    dict: Dict,
    unsaved: Vec<(&'a Value, &'a Value)>,
    at: usize,
    built: Option<&'a Value>,
    file: Option<&'a Value>,
    init: Option<&'a Value>,
    runtime: Option<&'a Value>,
    /// The key of the dict of the configuration this level changes in place, or the key a
    /// new dict goes under if it is not empty.
    place: Result<Value, Value>,
}

/// `config.py:_keep_out_of_config_file(config, unsaved, built, file, init, runtime)`: the
/// values of a source that is not saved replaced by those of the configuration file, in
/// place. `None` stands for `_MISSING`. The levels are walked with a stack of their own
/// (see [`deep`]).
pub fn keep_out_of_config_file(
    config: &mut Dict,
    unsaved: &Dict,
    built: Option<&Value>,
    file: Option<&Value>,
    init: Option<&Value>,
    runtime: Option<&Value>,
) {
    let mut stack = vec![KeepOut {
        dict: std::mem::take(config),
        unsaved: unsaved.iter().collect(),
        at: 0,
        built,
        file,
        init,
        runtime,
        place: Ok(Value::None),
    }];
    loop {
        let Some(level) = stack.last_mut() else {
            return;
        };
        let Some(&(key, value)) = level.unsaved.get(level.at) else {
            let Some(done) = stack.pop() else {
                return;
            };
            let node = done.dict;
            match (stack.last_mut(), done.place) {
                (None, _) => {
                    *config = node;
                    return;
                }
                // The dict of `config` itself, changed in place, also when emptied.
                (Some(parent), Ok(key)) => {
                    if let Some(slot) = parent.dict.get_mut(&key) {
                        *slot = Value::Dict(node);
                    }
                }
                // `if node: config[key] = node`
                (Some(parent), Err(key)) => {
                    if !node.is_empty() {
                        parent.dict.insert(key, Value::Dict(node));
                    }
                }
            }
            continue;
        };
        level.at += 1;
        let runtime_value = child(level.runtime, key);
        if let Some(runtime_value) = runtime_value
            && !(matches!(value, Value::Dict(_)) && matches!(runtime_value, Value::Dict(_)))
        {
            continue;
        }
        let config_value = level.dict.get(key);
        let in_config = config_value.is_some();
        let config_is_dict = matches!(config_value, Some(Value::Dict(_)));
        let built_value = child(level.built, key);
        let file_value = child(level.file, key);
        let init_value = child(level.init, key);
        let unchanged = match (config_value, built_value) {
            (None, None) => true,
            (Some(c), Some(b)) => py_eq(c, b),
            _ => false,
        };
        let held = file_value.is_some() || init_value.is_some() || runtime_value.is_some();
        if let Value::Dict(inner) = value
            && !inner.is_empty()
            && (held || !unchanged)
        {
            if !in_config && built_value.is_some() {
                continue;
            }
            let entered = if !in_config {
                Some((Dict::new(), Err(key.clone())))
            } else if config_is_dict {
                match level.dict.get_mut(key) {
                    Some(Value::Dict(dict)) => Some((std::mem::take(dict), Ok(key.clone()))),
                    _ => None,
                }
            } else {
                None
            };
            if let Some((dict, place)) = entered {
                stack.push(KeepOut {
                    dict,
                    unsaved: inner.iter().collect(),
                    at: 0,
                    built: built_value,
                    file: file_value,
                    init: init_value,
                    runtime: runtime_value,
                    place,
                });
                continue;
            }
        }
        if !unchanged {
            continue;
        }
        match file_value {
            None => {
                if let Some(old) = level.dict.remove(key) {
                    deep::drop_value(old);
                }
            }
            Some(file_value) => match level.dict.get_mut(key) {
                Some(slot) => deep::drop_value(std::mem::replace(slot, file_value.clone())),
                None => level.dict.insert(key.clone(), file_value.clone()),
            },
        }
    }
}
