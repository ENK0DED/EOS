//! Replays the golden cases of `parity/targets/profilestore.py`: the kinds, the registry
//! of profile types, the cache key of options and scenarios of the store on disk.

mod common;

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use common::encode;
use common::forms::{battery_form, inverter_form};
use eos_numeric::PyException as _;
use eos_parity::{Call, Case, Error as CaseError, Report, Value as Golden};
use eos_profile::Error;
use eos_profile::batteryprofileruntime::Interpolation;
use eos_profile::profilecurve::{CurveInterpolation, OutOfRangeBehavior};
use eos_profile::profilestore::{
    CompileSignature, Compiled, DocumentType, Logged, ProfileClass, ProfileStore, ProfileTypes,
    options_key, validated_kind,
};
use eos_profile::pyos;
use eos_profile::ttlcache::TtlCache;
use eos_pydantic::model;
use eos_pydantic::value::Value;
use regex::Regex;

/// Replays every call of a case with `replay`.
fn replay(name: &str, replay: impl Fn(&Call) -> Result<Result<Golden, Error>, CaseError>) {
    let case = Case::load(name).expect("the case loads");
    let mut report = Report::new();
    for call in &case.calls {
        let outcome = replay(call).expect("the arguments of the case");
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
}

fn strings(values: Vec<String>) -> Golden {
    Golden::List(values.into_iter().map(Golden::Str).collect())
}

/// A plain argument of the parity codec as a Python value (`None`, ints, floats, str,
/// lists).
fn plain_value(value: &Golden) -> Value {
    match value {
        Golden::Null => Value::None,
        Golden::Bool(flag) => Value::Bool(*flag),
        Golden::Int(int) => Value::from(*int),
        Golden::Float(float) => Value::Float(*float),
        Golden::Str(text) => Value::Str(text.clone()),
        Golden::List(items) => Value::List(items.iter().map(plain_value).collect()),
        other => panic!("no plain value: {}", other.describe()),
    }
}

/// The class a case names.
fn profile_class(name: &str) -> ProfileClass {
    match name {
        "BatteryProfileSettings" => DocumentType::Battery.profile_class(),
        "InverterProfileSettings" => DocumentType::Inverter.profile_class(),
        _ => ProfileClass::new("akkudoktoreos.devices.profile.profilestore", name, None),
    }
}

fn kind_type(kind: &str) -> DocumentType {
    match kind {
        "battery" => DocumentType::Battery,
        _ => DocumentType::Inverter,
    }
}

// --------------------------------------------------------------------------------------
// Module functions
// --------------------------------------------------------------------------------------

#[test]
fn kinds_and_the_registry() {
    replay("profile/store/validated_kind", |call| {
        let kind = plain_value(call.arg("kind")?);
        let owner = call.arg("owner")?.as_str()?;
        Ok(validated_kind(&kind, owner).map(|kind| encode(&kind)))
    });
    replay("profile/store/validated_kind_member", |call| {
        let member = Golden::List(vec![
            Golden::Str("enum".into()),
            call.arg("enum_class")?.clone(),
            call.arg("member")?.clone(),
        ]);
        let kind = common::decode(&member, &enums());
        let owner = call.arg("owner")?.as_str()?;
        Ok(validated_kind(&kind, owner).map(|kind| encode(&kind)))
    });
    replay("profile/store/profile_kind_of", |call| {
        let class = profile_class(call.arg("document_type")?.as_str()?);
        Ok(class.profile_kind().map(|kind| encode(&kind)))
    });
    replay("profile/store/profile_type", |call| {
        let kind = call.arg("kind")?.as_str()?;
        Ok(ProfileTypes::default()
            .profile_type(kind)
            .map(|class| Golden::Str(class.full_name())))
    });
    replay("profile/store/profile_kinds", |_| {
        let kinds = ProfileTypes::default().profile_kinds();
        Ok(Ok(Golden::List(kinds.iter().map(encode).collect())))
    });
    replay("profile/store/register_subclass", |call| {
        let class = defined(
            call.arg("module")?,
            call.arg("qualname")?,
            call.arg("kind")?,
            call.arg("own_kind")?,
        )?;
        let mut types = ProfileTypes::default();
        Ok(types
            .register(class)
            .and_then(|()| registry_form(&types).map(Golden::Map)))
    });
    replay("profile/store/register_subclass_sequence", |call| {
        let mut types = ProfileTypes::default();
        let mut outcomes = Vec::new();
        for class in call.arg("classes")?.as_list()? {
            let [module, qualname, kind, own_kind] = class.as_list()? else {
                panic!("a class of four parts");
            };
            let outcome = match types.register(defined(module, qualname, kind, own_kind)?) {
                Ok(()) => Golden::map([("ok", Golden::Null)]),
                Err(error) => Golden::map([(
                    "raises",
                    Golden::map([
                        ("type", Golden::Str(error.class_name().to_owned())),
                        ("message", Golden::Str(error.to_string())),
                    ]),
                )]),
            };
            outcomes.push(outcome);
        }
        Ok(registry_form(&types).map(|registry| {
            let mut map = eos_parity::Map::new();
            map.insert("outcomes", Golden::List(outcomes));
            for (key, value) in registry.iter() {
                map.insert(key.clone(), value.clone());
            }
            Golden::Map(map)
        }))
    });
    replay("profile/store/options_key", |call| {
        let signature = match call.arg("document_type")?.as_str()? {
            "BatteryProfileSettings" => CompileSignature::Battery,
            _ => CompileSignature::Options,
        };
        let options = float_options(call.arg("options")?)?;
        Ok(options_key(signature, &options).map(|key| {
            Golden::List(
                key.into_iter()
                    .map(|(name, value)| {
                        Golden::List(vec![Golden::Str(name), Golden::Float(value)])
                    })
                    .collect(),
            )
        }))
    });
}

/// `cachebox.TTLCache` with the time of the waits: real time in the reference.
#[test]
fn ttl_cache_of_cachebox() {
    replay("profile/store/ttl_cache", |call| {
        let maxsize = usize::try_from(call.arg("maxsize")?.as_i64()?).expect("a size");
        let ttl = Duration::from_secs_f64(call.arg("ttl")?.as_f64()?);
        let mut cache = match TtlCache::<Golden, Golden>::new(maxsize, ttl) {
            Ok(cache) => cache,
            Err(error) => return Ok(Err(error)),
        };
        let start = Instant::now();
        let mut elapsed = Duration::ZERO;
        let mut outcomes = Vec::new();
        for op in call.arg("ops")?.as_list()? {
            let op = op.as_list()?;
            let now = start + elapsed;
            outcomes.push(match op[0].as_str()? {
                "set" => {
                    cache.insert(op[1].clone(), op[2].clone(), now);
                    Golden::Null
                }
                "get" => cache.get(&op[1], now).cloned().unwrap_or(Golden::Null),
                "len" => Golden::Int(i64::try_from(cache.len()).expect("a length")),
                "clear" => {
                    cache.clear();
                    Golden::Null
                }
                "wait" => {
                    elapsed += Duration::from_secs_f64(op[1].as_f64()?);
                    Golden::Null
                }
                other => panic!("unknown op {other}"),
            });
        }
        Ok(Ok(Golden::List(outcomes)))
    });
}

/// `compile_profile` of classes that inherit it from `ProfileDocument`.
#[test]
fn inherited_compile_profile() {
    fn option_names(call: &Call) -> Result<Vec<String>, CaseError> {
        Ok(float_options(call.arg("options")?)?
            .into_iter()
            .map(|(name, _)| name)
            .collect())
    }
    replay("profile/store/inherited_compile_profile", |call| {
        let class = profile_class(call.arg("document_type")?.as_str()?);
        Ok(class
            .inherited_compile_profile(&option_names(call)?)
            .map(|_| Golden::Null))
    });
    replay("profile/store/defined_compile_profile", |call| {
        let class = defined(
            call.arg("module")?,
            call.arg("qualname")?,
            call.arg("kind")?,
            call.arg("own_kind")?,
        )?;
        Ok(class
            .inherited_compile_profile(&option_names(call)?)
            .map(|_| Golden::Null))
    });
}

/// The str enums of the package, which a kind of a case may be a member of.
fn enums() -> common::Registry {
    let mut registry = common::Registry::default();
    for class in [
        CurveInterpolation::class(),
        OutOfRangeBehavior::class(),
        Interpolation::class(),
    ] {
        registry.enums.insert(class.name.clone(), Arc::clone(class));
    }
    registry
}

/// `_define(module, qualname, kind, own_kind)` of the target: the class it defines.
fn defined(
    module: &Golden,
    qualname: &Golden,
    kind: &Golden,
    own_kind: &Golden,
) -> Result<ProfileClass, CaseError> {
    let kind = own_kind.as_bool()?.then(|| match kind {
        Golden::List(_) => common::decode(kind, &enums()),
        other => plain_value(other),
    });
    Ok(ProfileClass::new(
        module.as_str()?,
        qualname.as_str()?,
        kind,
    ))
}

/// `_registry()` of the target: the kinds and their classes.
fn registry_form(types: &ProfileTypes) -> Result<eos_parity::Map, Error> {
    let kinds = types.profile_kinds();
    let mut named = Vec::new();
    for kind in &kinds {
        let text = kind.as_str_like().expect("a validated kind");
        named.push(Golden::List(vec![
            encode(kind),
            Golden::Str(types.profile_type(text)?.full_name()),
        ]));
    }
    let mut map = eos_parity::Map::new();
    map.insert("kinds", Golden::List(kinds.iter().map(encode).collect()));
    map.insert("types", Golden::List(named));
    Ok(map)
}

fn float_options(options: &Golden) -> Result<Vec<(String, f64)>, CaseError> {
    options
        .as_map()?
        .iter()
        .map(|(name, value)| Ok((name.clone(), value.as_f64()?)))
        .collect()
}

// --------------------------------------------------------------------------------------
// Scenarios
// --------------------------------------------------------------------------------------

/// The package root of the reference: the package in this checkout.
fn package_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../src/akkudoktoreos")
        .canonicalize()
        .expect("the package of the checkout")
}

/// A fresh, empty directory of the scenario `index`.
fn scenario_root(index: usize) -> PathBuf {
    let root = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("eos-profile-{}-{index}", std::process::id()));
    if root.exists() {
        remove_tree(&root);
    }
    fs::create_dir_all(&root).expect("a scenario directory");
    // The path `os.path.abspath` gives back from a relative form, as `tempfile.mkdtemp`
    // gives the reference one.
    root.canonicalize().expect("a scenario directory")
}

/// `os.path.relpath(path)`: `path` relative to the working directory.
fn relative_path(path: &Path) -> PathBuf {
    let cwd = std::env::current_dir()
        .and_then(|cwd| cwd.canonicalize())
        .expect("the working directory");
    let common = cwd
        .components()
        .zip(path.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut relative = PathBuf::new();
    for _ in common..cwd.components().count() {
        relative.push("..");
    }
    for component in path.components().skip(common) {
        relative.push(component);
    }
    relative
}

/// Removes a scenario directory, making its folders writable first.
fn remove_tree(root: &Path) {
    fn writable(path: &Path) {
        if path.is_dir() && !path.is_symlink() {
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o755));
            if let Ok(entries) = fs::read_dir(path) {
                for entry in entries.flatten() {
                    writable(&entry.path());
                }
            }
        }
    }
    writable(root);
    let _ = fs::remove_dir_all(root);
}

/// The paths of a scenario as the target writes them.
struct Text {
    relative_root: String,
    root: String,
    package: String,
    temporary: Regex,
}

impl Text {
    fn text(&self, value: &str) -> String {
        let value = value
            .replace(&self.relative_root, "$REL")
            .replace(&self.root, "$ROOT")
            .replace(&self.package, "$PACKAGE");
        self.temporary
            .replace_all(&value, "${1}XXXXXXXX${2}")
            .into_owned()
    }

    fn path(&self, path: &Path) -> Golden {
        Golden::Str(self.text(&path.to_string_lossy()))
    }
}

/// The scenario state: the store, its root and the compiled profiles seen so far.
struct Scenario {
    store: ProfileStore,
    root: PathBuf,
    text: Text,
    compiled: Vec<Arc<Compiled>>,
    /// How far the step "wait" has moved the clock of the store.
    elapsed: Arc<Mutex<Duration>>,
    /// The errno the next sync of the store fails with, 0 for none.
    sync_errno: Arc<AtomicI32>,
    /// Whether that sync first puts a folder in place of the temporary file.
    sync_into_directory: Arc<AtomicBool>,
}

impl Scenario {
    /// `f"{root}/{relative}"`: a path as written, which the store has to normalize.
    fn joined(&self, relative: &str) -> PathBuf {
        PathBuf::from(format!("{}/{relative}", self.root.display()))
    }

    /// The index of the earlier compiled profile `compiled` is, or else of it as a new
    /// one.
    fn compiled_index(&mut self, compiled: &Arc<Compiled>) -> Result<usize, usize> {
        if let Some(index) = self.compiled.iter().position(|c| Arc::ptr_eq(c, compiled)) {
            return Ok(index);
        }
        self.compiled.push(Arc::clone(compiled));
        Err(self.compiled.len() - 1)
    }

    /// `_compiled_outcome`: the form of a new compiled profile or the earlier one it is.
    fn compiled_outcome(&mut self, compiled: &Arc<Compiled>) -> Golden {
        if let Ok(index) = self.compiled_index(compiled) {
            return Golden::map([("same_as", Golden::Int(index as i64))]);
        }
        let profile = match compiled.as_ref() {
            Compiled::Battery(profile) => battery_form(profile),
            Compiled::Inverter(profile) => inverter_form(profile),
        };
        Golden::map([
            ("new", Golden::Int(self.compiled.len() as i64 - 1)),
            ("profile", profile),
        ])
    }

    fn logged(&self, logged: Logged<PathBuf>) -> (Golden, Vec<String>) {
        (
            self.text.path(&logged.result),
            vec![self.text.text(&logged.log)],
        )
    }

    /// Runs one step: its result and the messages the reference logs with it.
    fn step(&mut self, step: &[Golden]) -> Result<Result<(Golden, Vec<String>), Error>, CaseError> {
        let name = step[0].as_str()?.to_owned();
        let args = &step[1..];
        let text_arg = |i: usize| args[i].as_str().map(str::to_owned);
        let plain = |result: Result<Golden, Error>| result.map(|golden| (golden, Vec::new()));
        let none = |result: Result<(), Error>| plain(result.map(|()| Golden::Null));
        let validated = |kind: &str, text: &str| -> Result<Value, Error> {
            Ok(model::model_validate_json(
                kind_type(kind).class(),
                text,
                None,
            )?)
        };
        Ok(match name.as_str() {
            "save" => {
                let (kind, profile, text) = (text_arg(0)?, text_arg(1)?, text_arg(2)?);
                validated(&kind, &text)
                    .and_then(|document| self.store.save(&profile, &document))
                    .map(|logged| self.logged(logged))
            }
            "save_profile" => {
                let (profile, text) = (text_arg(0)?, text_arg(1)?);
                validated("battery", &text)
                    .and_then(|document| self.store.save_profile(&profile, &document))
                    .map(|logged| self.logged(logged))
            }
            "load" => plain(
                self.store
                    .load(kind_type(&text_arg(0)?), &text_arg(1)?)
                    .map(|document| encode(&document)),
            ),
            "load_profile" => plain(self.store.load_profile(&text_arg(0)?).map(|d| encode(&d))),
            "load_file" => plain(
                self.store
                    .load_file(kind_type(&text_arg(0)?), &self.joined(&text_arg(1)?))
                    .map(|document| encode(&document)),
            ),
            "load_file_exact" => plain(
                self.store
                    .load_file(kind_type(&text_arg(0)?), Path::new(&text_arg(1)?))
                    .map(|document| encode(&document)),
            ),
            "get_id" => {
                let options = float_options(&args[2])?;
                match self
                    .store
                    .get(kind_type(&text_arg(0)?), &text_arg(1)?, &options)
                {
                    Ok(compiled) => {
                        let outcome = match self.compiled_index(&compiled) {
                            Ok(index) => ("same_as", index),
                            Err(index) => ("new", index),
                        };
                        Ok((
                            Golden::map([(outcome.0, Golden::Int(outcome.1 as i64))]),
                            Vec::new(),
                        ))
                    }
                    Err(error) => Err(error),
                }
            }
            "recent_ttl" => none(Ok(())), // applied when the store is made
            "wait" => {
                *self.elapsed.lock().expect("the clock") +=
                    Duration::from_secs_f64(args[0].as_f64()?);
                none(Ok(()))
            }
            "save_failing_sync" => {
                let (kind, profile, text) = (text_arg(0)?, text_arg(1)?, text_arg(2)?);
                let errno = i32::try_from(args[3].as_i64()?).expect("an errno");
                self.sync_errno.store(errno, AtomicOrdering::SeqCst);
                let saved = validated(&kind, &text)
                    .and_then(|document| self.store.save(&profile, &document))
                    .map(|logged| self.logged(logged));
                self.sync_errno.store(0, AtomicOrdering::SeqCst);
                saved
            }
            "save_failing_sync_into_directory" => {
                let (kind, profile, text) = (text_arg(0)?, text_arg(1)?, text_arg(2)?);
                let errno = i32::try_from(args[3].as_i64()?).expect("an errno");
                self.sync_errno.store(errno, AtomicOrdering::SeqCst);
                self.sync_into_directory.store(true, AtomicOrdering::SeqCst);
                let saved = validated(&kind, &text)
                    .and_then(|document| self.store.save(&profile, &document))
                    .map(|logged| self.logged(logged));
                self.sync_errno.store(0, AtomicOrdering::SeqCst);
                self.sync_into_directory
                    .store(false, AtomicOrdering::SeqCst);
                saved
            }
            "pathlib" => {
                let (method, written) = (text_arg(0)?, text_arg(1)?);
                let path = match written.strip_prefix("$ROOT") {
                    Some(rest) => PathBuf::from(format!("{}{rest}", self.root.display())),
                    None => PathBuf::from(&written),
                };
                plain(match method.as_str() {
                    "exists" => pyos::exists(&path).map(Golden::Bool),
                    "is_file" => pyos::is_file(&path).map(Golden::Bool),
                    "is_dir" => pyos::is_dir(&path).map(Golden::Bool),
                    "read_text" => pyos::read_text(&path).map(Golden::Str),
                    "mkdir" => pyos::mkdir_parents(&path).map(|()| Golden::Null),
                    other => panic!("unknown method {other}"),
                })
            }
            "write_named" => {
                let path = self
                    .root
                    .join(text_arg(0)?)
                    .join(OsStr::from_bytes(args[1].as_bytes()?));
                let bytes = args[2].as_bytes()?.to_vec();
                none(fs::write(&path, bytes).map_err(|e| pyos::os_error(&e, &path, None)))
            }
            "load_file_named" => {
                let path = self
                    .root
                    .join(text_arg(1)?)
                    .join(OsStr::from_bytes(args[2].as_bytes()?));
                plain(
                    self.store
                        .load_file(kind_type(&text_arg(0)?), &path)
                        .map(|document| encode(&document)),
                )
            }
            "symlink" => {
                let (link, target) = (self.root.join(text_arg(0)?), self.root.join(text_arg(1)?));
                none(
                    std::os::unix::fs::symlink(&target, &link)
                        .map_err(|e| pyos::os_error(&e, &target, Some(&link))),
                )
            }
            "readlink" => {
                let path = self.root.join(text_arg(0)?);
                let is_link = fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink());
                plain(if is_link {
                    fs::read_link(&path)
                        .map(|target| self.text.path(&target))
                        .map_err(|e| pyos::os_error(&e, &path, None))
                } else {
                    Ok(Golden::Null)
                })
            }
            "get" => {
                let options = float_options(&args[2])?;
                match self
                    .store
                    .get(kind_type(&text_arg(0)?), &text_arg(1)?, &options)
                {
                    Ok(compiled) => Ok((self.compiled_outcome(&compiled), Vec::new())),
                    Err(error) => Err(error),
                }
            }
            "from_profile_name" => {
                let (t_step, s_step) = (args[1].as_f64()?, args[2].as_f64()?);
                match self.store.from_profile_name(&text_arg(0)?, t_step, s_step) {
                    Ok(compiled) => Ok((self.compiled_outcome(&compiled), Vec::new())),
                    Err(error) => Err(error),
                }
            }
            "from_json_file" => {
                let (t_step, s_step) = (args[1].as_f64()?, args[2].as_f64()?);
                let path = self.joined(&text_arg(0)?);
                match self.store.from_json_file(&path, t_step, s_step) {
                    Ok(compiled) => Ok((self.compiled_outcome(&compiled), Vec::new())),
                    Err(error) => Err(error),
                }
            }
            "delete" => self
                .store
                .delete(kind_type(&text_arg(0)?), &text_arg(1)?)
                .map(|logged| self.logged(logged)),
            "list" => plain(
                self.store
                    .list_profiles(kind_type(&text_arg(0)?))
                    .map(|entries| Golden::List(entries.iter().map(encode).collect())),
            ),
            "path" => plain(
                self.store
                    .path(kind_type(&text_arg(0)?), &text_arg(1)?)
                    .map(|(path, exists)| {
                        Golden::List(vec![self.text.path(&path), Golden::Bool(exists)])
                    }),
            ),
            "existing_path" => plain(
                self.store
                    .existing_path(kind_type(&text_arg(0)?), &text_arg(1)?)
                    .map(|path| self.text.path(&path)),
            ),
            "user_dir" => plain(Ok(self
                .text
                .path(&self.store.user_dir(kind_type(&text_arg(0)?))))),
            "package_dir" => plain(Ok(self
                .text
                .path(&self.store.package_dir(kind_type(&text_arg(0)?))))),
            "filename" => plain(
                ProfileStore::filename(kind_type(&text_arg(0)?), &text_arg(1)?).map(Golden::Str),
            ),
            "clear_cache" => {
                let kind = if args[0].is_null() {
                    None
                } else {
                    Some(kind_type(&text_arg(0)?))
                };
                self.store.clear_cache(kind);
                none(Ok(()))
            }
            "write" => {
                let path = self.root.join(text_arg(0)?);
                let bytes = args[1].as_bytes()?.to_vec();
                none(
                    pyos::mkdir_parents(path.parent().expect("a parent")).and_then(|()| {
                        fs::write(&path, bytes).map_err(|e| pyos::os_error(&e, &path, None))
                    }),
                )
            }
            "mkdir" => none(pyos::mkdir_parents(&self.root.join(text_arg(0)?))),
            "chmod" => {
                let path = self.root.join(text_arg(0)?);
                let mode = u32::try_from(args[1].as_i64()?).expect("a mode");
                none(
                    fs::set_permissions(&path, fs::Permissions::from_mode(mode))
                        .map_err(|e| pyos::os_error(&e, &path, None)),
                )
            }
            "utime" => {
                let path = self.root.join(text_arg(0)?);
                let ns = u64::try_from(args[1].as_i64()?).expect("a time after 1970");
                let time = SystemTime::UNIX_EPOCH + Duration::from_nanos(ns);
                let times = fs::FileTimes::new().set_accessed(time).set_modified(time);
                none(
                    fs::File::open(&path)
                        .and_then(|file| file.set_times(times))
                        .map_err(|e| pyos::os_error(&e, &path, None)),
                )
            }
            "read" => {
                let path = self.root.join(text_arg(0)?);
                plain(
                    fs::read(&path)
                        .and_then(|bytes| Ok((bytes, fs::metadata(&path)?.permissions().mode())))
                        .map_err(|e| pyos::os_error(&e, &path, None))
                        .map(|(bytes, mode)| {
                            Golden::map([
                                ("bytes", Golden::Bytes(bytes)),
                                ("mode", Golden::Int(i64::from(mode & 0o7777))),
                            ])
                        }),
                )
            }
            "listdir" => {
                let path = self.root.join(text_arg(0)?);
                plain(
                    fs::read_dir(&path)
                        .map_err(|e| pyos::os_error(&e, &path, None))
                        .map(|entries| {
                            let mut names: Vec<String> = entries
                                .flatten()
                                .map(|entry| self.text.text(&entry.file_name().to_string_lossy()))
                                .collect();
                            names.sort();
                            strings(names)
                        }),
                )
            }
            other => panic!("unknown step {other}"),
        })
    }
}

/// `scenario(layout, steps)`: the outcome of each step on a fresh store. `"relative"`
/// gives the data folder relative to the working directory of the test.
fn scenario(call: &Call, index: usize) -> Result<Golden, CaseError> {
    let root = scenario_root(index);
    let relative_root = relative_path(&root);
    let layout = call.arg("layout")?.as_str()?;
    let package = if layout == "installed" {
        package_root()
    } else {
        root.join("package")
    };
    // The data folder as written; the store normalizes it as the Path of the
    // configuration is.
    let data_folder = match layout {
        "relative" => PathBuf::from(format!("{}/./data//", relative_root.display())),
        "nul" => root.join("da\0ta"),
        _ => root.join("data"),
    };
    let elapsed = Arc::new(Mutex::new(Duration::ZERO));
    let sync_errno = Arc::new(AtomicI32::new(0));
    let start = Instant::now();
    let clock = {
        let elapsed = Arc::clone(&elapsed);
        Arc::new(move || start + *elapsed.lock().expect("the clock"))
    };
    let sync_into_directory = Arc::new(AtomicBool::new(false));
    let sync = {
        let sync_errno = Arc::clone(&sync_errno);
        let into_directory = Arc::clone(&sync_into_directory);
        Arc::new(
            move |file: &fs::File| match sync_errno.load(AtomicOrdering::SeqCst) {
                0 => pyos::fsync(file),
                errno => {
                    // As the reference's os.fsync of the step: a folder takes the place
                    // of the temporary file before the sync fails.
                    if into_directory.load(AtomicOrdering::SeqCst) {
                        let fd = std::os::fd::AsRawFd::as_raw_fd(file);
                        let temporary = fs::read_link(format!("/proc/self/fd/{fd}"))?;
                        fs::remove_file(&temporary)?;
                        fs::create_dir(&temporary)?;
                    }
                    Err(std::io::Error::from_raw_os_error(errno))
                }
            },
        )
    };
    let steps = call.arg("steps")?.as_list()?;
    let mut store = ProfileStore::new(data_folder, &package)
        .with_clock(clock)
        .with_sync(sync);
    // `["recent_ttl", seconds]`, a first step only: the recent checks of the reference
    // made with another `PROFILE_RECHECK_INTERVAL_S`.
    if let Some(first) = steps.first()
        && first.as_list()?[0].as_str()? == "recent_ttl"
    {
        let ttl = Duration::from_secs_f64(first.as_list()?[1].as_f64()?);
        store = store
            .with_recheck_interval(ttl)
            .expect("a time to live above zero");
    }
    let mut scenario = Scenario {
        store,
        elapsed,
        sync_errno,
        sync_into_directory,
        text: Text {
            relative_root: relative_root.to_string_lossy().into_owned(),
            root: root.to_string_lossy().into_owned(),
            package: package_root().to_string_lossy().into_owned(),
            temporary: Regex::new(r"(\.[A-Za-z0-9._-]+\.)[a-z0-9_]{8}(\.tmp)").expect("a regex"),
        },
        root: root.clone(),
        compiled: Vec::new(),
    };
    let mut outcomes = Vec::new();
    for step in steps {
        let outcome = match scenario.step(step.as_list()?)? {
            Ok((result, log)) if log.is_empty() => Golden::map([("ok", result)]),
            Ok((result, log)) => Golden::map([(
                "ok",
                Golden::map([("result", result), ("log", strings(log))]),
            )]),
            Err(error) => Golden::map([(
                "raises",
                Golden::map([
                    ("type", Golden::Str(error.class_name().to_owned())),
                    (
                        "message",
                        Golden::Str(scenario.text.text(&error.to_string())),
                    ),
                ]),
            )]),
        };
        outcomes.push(outcome);
    }
    remove_tree(&root);
    Ok(Golden::List(outcomes))
}

#[test]
fn scenarios_of_the_store() {
    let case = Case::load("profile/store/scenario").expect("the case loads");
    let mut report = Report::new();
    for (index, call) in case.calls.iter().enumerate() {
        let outcome = scenario(call, index).expect("the arguments of the case");
        report.add(call.compare_result(outcome));
    }
    report.finish();
}
