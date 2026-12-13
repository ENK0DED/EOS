//! Profile kinds, the registry of profile types and the store of profile documents
//! (`profilestore.py`).
//!
//! The reference store is a process-wide singleton that reads its two directories from
//! the configuration. Here a [`ProfileStore`] is created with the data folder
//! (`general.data_folder_path`) and the package root (`package_root_path`) as arguments.
//! The debug messages the reference logs with loguru are returned with the results of
//! [`ProfileStore::save`] and [`ProfileStore::delete`] instead.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use eos_pydantic::model;
use eos_pydantic::schema::{Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::serialize::{self, DumpOptions};
use eos_pydantic::value::{Dict, Value};

use crate::Error;
use crate::batteryprofile::{BatteryDocument, battery_profile_settings, refuse_self_option};
use crate::batteryprofileruntime::{BatteryProfile, compile_battery_profile};
use crate::declare::{PROFILESTORE_MODULE, extra, literal};
use crate::inverterprofile::{self, InverterProfile, inverter_profile_settings};
use crate::pyjson;
use crate::pyos;
use crate::ttlcache::TtlCache;

/// `PROFILE_SUFFIX`.
pub const PROFILE_SUFFIX: &str = ".json";

/// `RESERVED_PROFILE_NAMES`.
pub const RESERVED_PROFILE_NAMES: [&str; 1] = ["schema"];

/// `PROFILE_RECHECK_INTERVAL_S`: how long `get` trusts a recent check [s].
pub const PROFILE_RECHECK_INTERVAL: Duration = Duration::from_secs(1);

/// `PROFILE_RECENT_MAXSIZE`.
pub const PROFILE_RECENT_MAXSIZE: usize = 256;

/// Locks a mutex; a poisoned one (a panic elsewhere) still holds consistent data here.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// --------------------------------------------------------------------------------------
// Kinds and the registry of profile types
// --------------------------------------------------------------------------------------

/// `_KIND_PATTERN.match(kind)` of `^[a-z][a-z0-9]*$`: `$` also matches before a final
/// line break, so `"battery\n"` is a valid kind.
fn kind_matches(kind: &str) -> bool {
    let kind = kind.strip_suffix('\n').unwrap_or(kind);
    let mut chars = kind.chars();
    chars.next().is_some_and(|c| c.is_ascii_lowercase())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
}

/// `_validated_kind(kind, owner)`: `kind` itself if it is a str of a valid kind.
///
/// A member of a str enum is a `str` too: its value is matched and the member returned.
///
/// # Errors
///
/// `ValueError` `Invalid profile kind {kind!r} of {owner}: use lowercase letters and digits.`
pub fn validated_kind(kind: &Value, owner: &str) -> Result<Value, Error> {
    match kind.as_str_like() {
        Some(text) if kind_matches(text) => Ok(kind.clone()),
        _ => Err(Error::value(format!(
            "Invalid profile kind {} of {owner}: use lowercase letters and digits.",
            kind.repr()
        ))),
    }
}

/// The text of a validated kind (a str or a member of a str enum).
fn kind_text(kind: &Value) -> &str {
    kind.as_str_like().unwrap_or_default()
}

/// `ProfileDocument(BaseModel, Generic[CompiledT])`: the base of the profile documents,
/// generic over their compiled form (`CompiledT`, the return type of `compile_profile`).
///
/// It has no field and the configuration of `BaseModel`. Its parametrized classes are
/// classes of their own ([`parametrized_profile_document`]): `ProfileDocument[BatteryProfile]`
/// ([`crate::batteryprofile::profile_document_of_battery_profile`]),
/// `ProfileDocument[InverterProfile]`
/// ([`crate::inverterprofile::profile_document_of_inverter_profile`]) and
/// `ProfileDocument[Any]` ([`profile_document_of_any`]).
pub fn profile_document() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ProfileDocument")
            .module(PROFILESTORE_MODULE)
            .build()
    })
}

/// `ProfileDocument[compiled]`, as pydantic creates it where it is first written (`module`).
///
/// Its name and qualname are `ProfileDocument[{compiled}]`; it is a subclass of
/// [`profile_document`], and `==` and validation take that as its generic origin: an
/// instance of it equals one of the origin or of another parametrization with the same
/// fields, and an instance of the origin is validated again where this class is expected.
#[must_use]
pub fn parametrized_profile_document(compiled: &str, module: &str) -> Arc<ModelClass> {
    ModelBuilder::new(&format!("ProfileDocument[{compiled}]"))
        .module(module)
        .generic_of(profile_document())
        .build()
}

/// `ProfileDocument[Any]`, which `profilestore.py` creates for the bound of `DocumentT`.
pub fn profile_document_of_any() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| parametrized_profile_document("Any", PROFILESTORE_MODULE))
}

/// A profile type (a `ProfileDocument` subclass) as far as the registry sees it.
#[derive(Debug, Clone)]
pub struct ProfileClass {
    /// `__module__`.
    pub module: String,
    /// `__qualname__`.
    pub qualname: String,
    /// `__name__`: the last part of the qualified name, as a `class` statement gives.
    pub name: String,
    /// `profile_kind`, `None` where the class has none.
    pub kind: Option<Value>,
}

impl ProfileClass {
    /// A class of the module `module`; its `__name__` is the last part of `qualname`.
    #[must_use]
    pub fn new(module: &str, qualname: &str, kind: Option<Value>) -> Self {
        Self {
            module: module.to_owned(),
            qualname: qualname.to_owned(),
            name: qualname.rsplit('.').next().unwrap_or(qualname).to_owned(),
            kind,
        }
    }

    /// `f"{module}.{qualname}"`.
    #[must_use]
    pub fn full_name(&self) -> String {
        format!("{}.{}", self.module, self.qualname)
    }

    /// `profile_kind(document_type)`: the validated kind, as the class holds it.
    ///
    /// # Errors
    ///
    /// See [`validated_kind`] (naming `__name__`); a class without a kind has the kind
    /// `None`.
    pub fn profile_kind(&self) -> Result<Value, Error> {
        validated_kind(self.kind.as_ref().unwrap_or(&Value::None), &self.name)
    }

    /// `ProfileDocument.compile_profile(self, **options)`, the method a class inherits
    /// unless it overrides it, as the two profile types of the package do (they compile
    /// through [`DocumentType::compile_profile`]).
    ///
    /// # Errors
    ///
    /// `TypeError` of an option `self`, otherwise always `NotImplementedError`
    /// `f"{type(self).__name__} does not implement compile_profile"`.
    pub fn inherited_compile_profile(&self, options: &[String]) -> Result<Compiled, Error> {
        refuse_self_option("ProfileDocument", options)?;
        Err(Error::py(
            "NotImplementedError",
            format!("{} does not implement compile_profile", self.name),
        ))
    }
}

/// The registered profile types by kind (`_PROFILE_TYPES`), in the order of registration.
///
/// A key is a str or a member of a str enum; keys of the same text are the same key, and
/// the first one stays (a dict keeps its key when a value is assigned again).
#[derive(Debug, Clone)]
pub struct ProfileTypes {
    types: Vec<(Value, ProfileClass)>,
}

impl Default for ProfileTypes {
    /// The two profile types of the package.
    fn default() -> Self {
        let mut types = Self { types: Vec::new() };
        for document_type in [DocumentType::Battery, DocumentType::Inverter] {
            types.types.push((
                Value::from(document_type.kind()),
                document_type.profile_class(),
            ));
        }
        types
    }
}

impl ProfileTypes {
    /// `ProfileDocument.__pydantic_init_subclass__`: registers a subclass that sets its
    /// own `profile_kind` (`class.kind` is `Some`); a class without one is not registered.
    ///
    /// # Errors
    ///
    /// The `ValueError` of an invalid kind (naming `__name__`), and `Profile kind
    /// '{kind}' of {qualname} is already used by {module}.{qualname}.` for a kind of
    /// another class (`{kind}` is `format()` of the new kind: `Class.MEMBER` for a member
    /// of a `(str, Enum)`). The same class (module and qualified name) replaces the
    /// registered one under the registered key.
    pub fn register(&mut self, class: ProfileClass) -> Result<(), Error> {
        let Some(kind) = &class.kind else {
            return Ok(());
        };
        let kind = validated_kind(kind, &class.name)?;
        if let Some((_, registered)) = self
            .types
            .iter_mut()
            .find(|(key, _)| kind_text(key) == kind_text(&kind))
        {
            if (&registered.module, &registered.qualname) != (&class.module, &class.qualname) {
                return Err(Error::value(format!(
                    "Profile kind '{}' of {} is already used by {}.",
                    kind.str(),
                    class.qualname,
                    registered.full_name()
                )));
            }
            *registered = class;
            return Ok(());
        }
        self.types.push((kind, class));
        Ok(())
    }

    /// `profile_type(kind)`: the class registered for a kind.
    ///
    /// # Errors
    ///
    /// `KeyError` `Unknown profile kind '{kind}'` (its `str()` is the `repr` of the message).
    pub fn profile_type(&self, kind: &str) -> Result<&ProfileClass, Error> {
        self.types
            .iter()
            .find(|(key, _)| kind_text(key) == kind)
            .map(|(_, class)| class)
            .ok_or_else(|| {
                Error::py(
                    "KeyError",
                    Value::Str(format!("Unknown profile kind '{kind}'")).repr(),
                )
            })
    }

    /// `profile_kinds()`: the registered kinds as the registry holds them, sorted by text.
    #[must_use]
    pub fn profile_kinds(&self) -> Vec<Value> {
        let mut kinds: Vec<Value> = self.types.iter().map(|(kind, _)| kind.clone()).collect();
        kinds.sort_by(|a, b| kind_text(a).cmp(kind_text(b)));
        kinds
    }
}

/// The parameters of a `compile_profile` signature after `self`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompileSignature {
    /// `(self, t_step=1.0, s_step=1.0, **options)` of `BatteryProfileSettings`.
    Battery,
    /// `(self, **options)` of `InverterProfileSettings` and of `ProfileDocument`.
    Options,
}

/// The cache key part of compile options: `(name, value)` sorted by name.
pub type OptionsKey = Vec<(String, f64)>;

/// `_options_key(document_type, options)`: the options with the defaults of the
/// signature filled in, sorted by name.
///
/// Option values are floats here, the only ones the callers pass.
///
/// # Errors
///
/// `TypeError` `multiple values for argument 'self'` of `Signature.bind`.
pub fn options_key(
    signature: CompileSignature,
    options: &[(String, f64)],
) -> Result<OptionsKey, Error> {
    if options.iter().any(|(name, _)| name == "self") {
        return Err(Error::type_error("multiple values for argument 'self'"));
    }
    let mut effective: Vec<(String, f64)> = Vec::new();
    if signature == CompileSignature::Battery {
        for name in ["t_step", "s_step"] {
            let value = options
                .iter()
                .find(|(n, _)| n == name)
                .map_or(1.0, |(_, v)| *v);
            effective.push((name.to_owned(), value));
        }
    }
    for (name, value) in options {
        if !effective.iter().any(|(n, _)| n == name) {
            effective.push((name.clone(), *value));
        }
    }
    effective.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(effective)
}

// --------------------------------------------------------------------------------------
// The profile types of the package
// --------------------------------------------------------------------------------------

/// A profile type of the package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DocumentType {
    /// `BatteryProfileSettings` (kind `battery`).
    Battery,
    /// `InverterProfileSettings` (kind `inverter`).
    Inverter,
}

impl DocumentType {
    /// `profile_kind`.
    #[must_use]
    pub fn kind(self) -> &'static str {
        match self {
            Self::Battery => "battery",
            Self::Inverter => "inverter",
        }
    }

    /// The model class.
    #[must_use]
    pub fn class(self) -> &'static Arc<ModelClass> {
        match self {
            Self::Battery => battery_profile_settings(),
            Self::Inverter => inverter_profile_settings(),
        }
    }

    /// The class as the registry sees it.
    #[must_use]
    pub fn profile_class(self) -> ProfileClass {
        let class = self.class();
        ProfileClass::new(
            class.module.as_deref().unwrap_or_default(),
            class.qualified_name(),
            Some(Value::from(self.kind())),
        )
    }

    /// The signature of `compile_profile`.
    #[must_use]
    pub fn signature(self) -> CompileSignature {
        match self {
            Self::Battery => CompileSignature::Battery,
            Self::Inverter => CompileSignature::Options,
        }
    }

    /// The type of a validated document.
    #[must_use]
    pub fn of(document: &Value) -> Option<Self> {
        let Value::Model(instance) = document else {
            return None;
        };
        [Self::Battery, Self::Inverter]
            .into_iter()
            .find(|document_type| Arc::ptr_eq(&instance.class, document_type.class()))
    }

    /// `compile_profile(**options)` of a validated document.
    ///
    /// # Errors
    ///
    /// The `TypeError` of unknown options, then the errors of the compilation.
    pub fn compile_profile(
        self,
        document: &Value,
        options: &[(String, f64)],
    ) -> Result<Compiled, Error> {
        match self {
            Self::Battery => {
                let mut t_step = 1.0;
                let mut s_step = 1.0;
                let mut unknown = Vec::new();
                for (name, value) in options {
                    match name.as_str() {
                        "t_step" => t_step = *value,
                        "s_step" => s_step = *value,
                        _ => unknown.push(name.clone()),
                    }
                }
                BatteryDocument::from_value(document)?
                    .compile_profile(t_step, s_step, &unknown)
                    .map(Compiled::Battery)
            }
            Self::Inverter => {
                let names: Vec<String> = options.iter().map(|(name, _)| name.clone()).collect();
                inverterprofile::compile_profile(document, &names).map(Compiled::Inverter)
            }
        }
    }
}

/// A compiled profile; it lives behind an `Arc`, so the sizes of the variants do not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Compiled {
    /// A battery profile.
    Battery(BatteryProfile),
    /// An inverter profile.
    Inverter(InverterProfile),
}

/// `ProfileEntry`: a profile available in the store.
pub fn profile_entry() -> &'static Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ProfileEntry")
            .module(PROFILESTORE_MODULE)
            .field(
                "name",
                Type::Str,
                Field::required().json_schema_extra(extra(
                    "Profile name, without the '.json' suffix.",
                    Some(vec![Value::from("generic-lfp")]),
                )),
            )
            .field(
                "source",
                literal(&["user", "package"]),
                Field::required().json_schema_extra(extra(
                    "Where the document in effect comes from: 'user' (user data directory, \
                     editable) or 'package' (shipped with EOS, read only).",
                    Some(vec![Value::from("package")]),
                )),
            )
            .field(
                "packaged",
                Type::Bool,
                Field::required().json_schema_extra(extra(
                    "Whether a packaged profile of this name exists. Deleting a user profile \
                     that overrides it makes the packaged profile apply again.",
                    Some(vec![Value::Bool(true)]),
                )),
            )
            .build()
    })
}

/// `PROFILE_NAME_PATTERN.fullmatch(name)` of `[A-Za-z0-9][A-Za-z0-9._-]{0,99}`.
#[must_use]
pub fn valid_profile_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && name.chars().count() <= 100
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// `Path.stem` of a file name that ends in `.json`, on the bytes of the name.
fn json_stem(name: &OsStr) -> Option<&OsStr> {
    let bytes = name.as_bytes();
    let stem = bytes.strip_suffix(PROFILE_SUFFIX.as_bytes())?;
    // ".json" itself has no suffix: its stem is the whole name.
    Some(if stem.is_empty() {
        name
    } else {
        OsStr::from_bytes(stem)
    })
}

/// `_profile_names(directory)`: the valid profile names of the `*.json` files.
///
/// `glob` ignores the errors of scanning the directory; `is_dir` of the directory and
/// `is_file` of every match (before its name is checked) raise theirs.
///
/// # Errors
///
/// The `OSError` of `is_dir` and `is_file` (see [`pyos::is_file`]).
fn profile_names(directory: &Path) -> Result<Vec<String>, Error> {
    if !pyos::is_dir(directory)? {
        return Ok(Vec::new());
    }
    let mut names = Vec::new();
    for name in pyos::entry_names(directory).unwrap_or_default() {
        let Some(stem) = json_stem(&name) else {
            continue;
        };
        // A stem that is no UTF-8 holds a surrogate in Python, which the pattern of a
        // name never matches; `is_file` comes first all the same.
        if pyos::is_file(&directory.join(&name))?
            && let Some(stem) = stem.to_str()
            && valid_profile_name(stem)
            && !RESERVED_PROFILE_NAMES.contains(&stem)
        {
            names.push(stem.to_owned());
        }
    }
    names.sort();
    names.dedup();
    Ok(names)
}

// --------------------------------------------------------------------------------------
// The store
// --------------------------------------------------------------------------------------

/// The state of a file a compiled profile was built from: `(st_mtime_ns, st_size)`.
type FileState = (i128, u64);

/// A compiled profile in the cache: type, file, options.
type CacheKey = (DocumentType, PathBuf, OptionsKey);

/// A recently checked profile: type, name, options.
type RecentKey = (DocumentType, String, OptionsKey);

/// The monotonic clock the recent checks are aged by: [`Instant::now`] unless a test
/// injects one ([`ProfileStore::with_clock`]).
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

/// The caches, guarded together (`_cache_lock`).
struct Caches {
    compiled: Vec<(CacheKey, FileState, Arc<Compiled>)>,
    /// `_recent`: `cachebox.TTLCache(PROFILE_RECENT_MAXSIZE, PROFILE_RECHECK_INTERVAL_S)`.
    recent: TtlCache<RecentKey, Arc<Compiled>>,
    generation: u64,
    write_locks: HashMap<PathBuf, Arc<Mutex<()>>>,
}

impl Caches {
    /// Empty caches whose recent checks are trusted for `recheck_interval`.
    fn new(recheck_interval: Duration) -> Result<Self, Error> {
        Ok(Self {
            compiled: Vec::new(),
            recent: TtlCache::new(PROFILE_RECENT_MAXSIZE, recheck_interval)?,
            generation: 0,
            write_locks: HashMap::new(),
        })
    }
}

impl Caches {
    /// `_invalidate`: drops the compiled profiles of a file and all recent checks.
    fn invalidate(&mut self, path: &Path) {
        self.compiled
            .retain(|((_, key_path, _), _, _)| key_path != path);
        self.recent.clear();
        self.generation += 1;
    }
}

/// Two option keys are the same cache slot if their names and values are equal.
fn same_options(a: &OptionsKey, b: &OptionsKey) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| x.0 == y.0 && x.1 == y.1)
}

/// The store of profile documents of all profile types (`class ProfileStore`).
pub struct ProfileStore {
    data_folder: PathBuf,
    package_root: PathBuf,
    caches: Mutex<Caches>,
    clock: Clock,
    sync: pyos::SyncFile,
}

/// A result and the debug message the reference logs with it.
#[derive(Debug, Clone, PartialEq)]
pub struct Logged<T> {
    /// The result.
    pub result: T,
    /// The message of `logger.debug`.
    pub log: String,
}

impl ProfileStore {
    /// A store of the data folder (`general.data_folder_path`) and the package root
    /// (`package_root_path`). The folders are taken as the `Path`s of the configuration
    /// are ([`pyos::pure_path`]).
    #[must_use]
    pub fn new(data_folder: impl Into<PathBuf>, package_root: impl Into<PathBuf>) -> Self {
        Self {
            data_folder: data_folder.into(),
            package_root: package_root.into(),
            caches: Mutex::new(Caches {
                compiled: Vec::new(),
                recent: TtlCache::of_nonzero_ttl(PROFILE_RECENT_MAXSIZE, PROFILE_RECHECK_INTERVAL),
                generation: 0,
                write_locks: HashMap::new(),
            }),
            clock: Arc::new(Instant::now),
            sync: Arc::new(pyos::fsync),
        }
    }

    /// The store with `clock` in place of [`Instant::now`]: the recent checks of
    /// [`Self::get`] age by it, so a test sets their age.
    #[must_use]
    pub fn with_clock(mut self, clock: Clock) -> Self {
        self.clock = clock;
        self
    }

    /// The store with its recent checks trusted for `recheck_interval` in place of
    /// [`PROFILE_RECHECK_INTERVAL`] (the reference built with another
    /// `PROFILE_RECHECK_INTERVAL_S`); the caches start empty.
    ///
    /// # Errors
    ///
    /// The `ValueError` of `TTLCache` for a zero interval.
    pub fn with_recheck_interval(mut self, recheck_interval: Duration) -> Result<Self, Error> {
        self.caches = Mutex::new(Caches::new(recheck_interval)?);
        Ok(self)
    }

    /// The store with `sync` in place of `os.fsync` ([`pyos::fsync`]) in
    /// [`Self::save`], so a test can make it fail.
    #[must_use]
    pub fn with_sync(mut self, sync: pyos::SyncFile) -> Self {
        self.sync = sync;
        self
    }

    /// `user_dir`: `<data_folder>/profile/<kind>`, the write location, as a `Path` of
    /// Python writes it ([`pyos::pure_path`]).
    #[must_use]
    pub fn user_dir(&self, document_type: DocumentType) -> PathBuf {
        pyos::pure_path(&self.data_folder.join("profile").join(document_type.kind()))
    }

    /// `package_dir`: `<package_root>/data/profile/<kind>`, read only, as a `Path` of
    /// Python writes it.
    #[must_use]
    pub fn package_dir(&self, document_type: DocumentType) -> PathBuf {
        pyos::pure_path(
            &self
                .package_root
                .join("data")
                .join("profile")
                .join(document_type.kind()),
        )
    }

    /// `_filename`: `<name>.json` of a valid name.
    ///
    /// # Errors
    ///
    /// `ValueError` of an invalid or a reserved name.
    pub fn filename(document_type: DocumentType, name: &str) -> Result<String, Error> {
        let kind = document_type.kind();
        if !valid_profile_name(name) {
            return Err(Error::value(format!(
                "Invalid {kind} profile name '{name}': use letters, digits, '.', '_' and \
                 '-', starting with a letter or digit (at most 100 characters)."
            )));
        }
        if RESERVED_PROFILE_NAMES.contains(&name) {
            return Err(Error::value(format!(
                "The {kind} profile name '{name}' is reserved."
            )));
        }
        Ok(format!("{name}{PROFILE_SUFFIX}"))
    }

    /// `path`: the document of a profile, user directory first, and whether it exists.
    ///
    /// # Errors
    ///
    /// The `ValueError` of an invalid name, the `OSError` of `is_file` (a directory
    /// without search permission, see [`pyos::is_file`]).
    pub fn path(&self, document_type: DocumentType, name: &str) -> Result<(PathBuf, bool), Error> {
        let filename = Self::filename(document_type, name)?;
        let user_dir = self.user_dir(document_type);
        for directory in [&user_dir, &self.package_dir(document_type)] {
            let candidate = directory.join(&filename);
            if pyos::is_file(&candidate)? {
                return Ok((candidate, true));
            }
        }
        Ok((user_dir.join(filename), false))
    }

    /// `existing_path`: the path of an existing document.
    ///
    /// # Errors
    ///
    /// Those of [`Self::path`], `FileNotFoundError` naming the expected path and the
    /// searched directories.
    pub fn existing_path(&self, document_type: DocumentType, name: &str) -> Result<PathBuf, Error> {
        let (path, exists) = self.path(document_type, name)?;
        if !exists {
            let parent = path.parent().unwrap_or(&path);
            return Err(Error::py(
                "FileNotFoundError",
                format!(
                    "No {} profile for '{name}': expected {}. Available profiles are the \
                     {PROFILE_SUFFIX} files in {} and {}.",
                    document_type.kind(),
                    path.display(),
                    parent.display(),
                    self.package_dir(document_type).display()
                ),
            ));
        }
        Ok(path)
    }

    /// `list_profiles`: `ProfileEntry` instances sorted by name.
    ///
    /// # Errors
    ///
    /// The `OSError` of `is_dir` and `is_file` of the two directories (see
    /// [`pyos::is_file`]).
    pub fn list_profiles(&self, document_type: DocumentType) -> Result<Vec<Value>, Error> {
        let user = profile_names(&self.user_dir(document_type))?;
        let package = profile_names(&self.package_dir(document_type))?;
        let mut names: Vec<&String> = user.iter().chain(&package).collect();
        names.sort();
        names.dedup();
        names
            .into_iter()
            .map(|name| {
                let source = if user.contains(name) {
                    "user"
                } else {
                    "package"
                };
                let data = Dict::from_str_pairs(vec![
                    ("name".to_owned(), Value::Str(name.clone())),
                    ("source".to_owned(), Value::from(source)),
                    ("packaged".to_owned(), Value::Bool(package.contains(name))),
                ]);
                model::model_validate(profile_entry(), &Value::Dict(data), None)
                    .map_err(Error::from)
            })
            .collect()
    }

    /// `load_file`: the validated document of a file. The path is taken as `Path(path)`
    /// takes it ([`pyos::pure_path`]: a trailing slash, repeated slashes and `.` parts
    /// dropped).
    ///
    /// # Errors
    ///
    /// `ValueError` `embedded null byte`, the `OSError` and `UnicodeDecodeError` of
    /// reading, the `ValidationError` of the document.
    pub fn load_file(&self, document_type: DocumentType, path: &Path) -> Result<Value, Error> {
        let content = pyos::read_text(&pyos::pure_path(path))?;
        Ok(model::model_validate_json(
            document_type.class(),
            &content,
            None,
        )?)
    }

    /// `load`: the validated document of a profile by name.
    ///
    /// # Errors
    ///
    /// Those of [`Self::existing_path`] and [`Self::load_file`].
    pub fn load(&self, document_type: DocumentType, name: &str) -> Result<Value, Error> {
        let path = self.existing_path(document_type, name)?;
        self.load_file(document_type, &path)
    }

    /// The lock that serializes writes of one file.
    fn write_lock(&self, path: &Path) -> Arc<Mutex<()>> {
        let mut caches = lock(&self.caches);
        Arc::clone(caches.write_locks.entry(path.to_path_buf()).or_default())
    }

    /// `save`: writes a document atomically to the user directory of its type.
    ///
    /// The text is `model_dump_json(indent=2)` of `PydanticBaseModel`: `json.dumps` of
    /// `model_dump()`, see [`dump_document`]. The file has mode 0o600 (of `mkstemp`).
    ///
    /// # Errors
    ///
    /// The `ValueError` of an invalid name, the `OSError` of creating the directories, the
    /// temporary file or of replacing the file. `Error::Undefined` for a value that is no
    /// profile document.
    pub fn save(&self, name: &str, document: &Value) -> Result<Logged<PathBuf>, Error> {
        let document_type = DocumentType::of(document).ok_or_else(|| {
            Error::Undefined("save of a value that is no profile document".into())
        })?;
        let path = self
            .user_dir(document_type)
            .join(Self::filename(document_type, name)?);
        let content = dump_document(document)?;
        let write_lock = self.write_lock(&path);
        {
            let _guard = lock(&write_lock);
            let parent = path.parent().unwrap_or(&path);
            pyos::mkdir_parents(parent)?;
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (file, tmp_name) = pyos::mkstemp(parent, &format!(".{file_name}."), ".tmp")?;
            let written = pyos::write_synced(file, &content, self.sync.as_ref())
                .and_then(|()| pyos::replace(&tmp_name, &path));
            if let Err(error) = written {
                // `Path(tmp_name).unlink(missing_ok=True)`: another error replaces the first.
                if let Err(unlinked) = pyos::unlink(&tmp_name)
                    && !pyos::is_errno(&unlinked, "FileNotFoundError")
                {
                    return Err(unlinked);
                }
                return Err(error);
            }
            lock(&self.caches).invalidate(&path);
        }
        let log = format!(
            "Saved {} profile '{name}' to {}",
            document_type.kind(),
            path.display()
        );
        Ok(Logged { result: path, log })
    }

    /// `delete`: removes a document of the user directory.
    ///
    /// # Errors
    ///
    /// The `ValueError` of an invalid name or of a path that is no file,
    /// `PermissionError` of a packaged profile, `FileNotFoundError` of no profile, and
    /// other `OSError`s of `exists`, `is_file` and `unlink`.
    pub fn delete(
        &self,
        document_type: DocumentType,
        name: &str,
    ) -> Result<Logged<PathBuf>, Error> {
        let filename = Self::filename(document_type, name)?;
        let path = self.user_dir(document_type).join(&filename);
        let kind = document_type.kind();
        let write_lock = self.write_lock(&path);
        {
            let _guard = lock(&write_lock);
            if pyos::exists(&path)? && !pyos::is_file(&path)? {
                return Err(Error::value(format!(
                    "The {kind} profile '{name}' is not a file: {}.",
                    path.display()
                )));
            }
            if let Err(error) = pyos::unlink(&path) {
                if !pyos::is_errno(&error, "FileNotFoundError") {
                    return Err(error);
                }
                if pyos::is_file(&self.package_dir(document_type).join(&filename))? {
                    return Err(Error::py(
                        "PermissionError",
                        format!(
                            "The {kind} profile '{name}' is packaged with EOS and cannot be \
                             deleted."
                        ),
                    ));
                }
                let parent = path.parent().unwrap_or(&path);
                return Err(Error::py(
                    "FileNotFoundError",
                    format!("No {kind} profile for '{name}' in {}.", parent.display()),
                ));
            }
            lock(&self.caches).invalidate(&path);
        }
        let log = format!("Deleted {kind} profile '{name}' at {}", path.display());
        Ok(Logged { result: path, log })
    }

    /// `get(document_type, name, **options)`: the compiled profile, cached per type,
    /// file and options.
    ///
    /// The same `Arc` is returned while the file keeps its modification time and size.
    /// A check is trusted for [`PROFILE_RECHECK_INTERVAL`] of the clock (at most
    /// [`PROFILE_RECENT_MAXSIZE`] of them, see [`TtlCache`]).
    ///
    /// # Errors
    ///
    /// `TypeError` `ProfileStore.get() got multiple values for argument '...'` of the
    /// option names `self`, `document_type` and `name`; those of [`options_key`],
    /// [`Self::existing_path`], `stat`, [`Self::load_file`] and of the compilation.
    pub fn get(
        &self,
        document_type: DocumentType,
        name: &str,
        options: &[(String, f64)],
    ) -> Result<Arc<Compiled>, Error> {
        if let Some((argument, _)) = options
            .iter()
            .find(|(n, _)| matches!(n.as_str(), "self" | "document_type" | "name"))
        {
            return Err(Error::type_error(format!(
                "ProfileStore.get() got multiple values for argument '{argument}'"
            )));
        }
        let key_options = options_key(document_type.signature(), options)?;
        let recent_key: RecentKey = (document_type, name.to_owned(), key_options.clone());
        let generation = {
            let caches = lock(&self.caches);
            if let Some(compiled) = caches.recent.get(&recent_key, (self.clock)()) {
                return Ok(Arc::clone(compiled));
            }
            caches.generation
        };
        let path = self.existing_path(document_type, name)?;
        let state = pyos::stat(&path)?;
        let cached = {
            let caches = lock(&self.caches);
            caches
                .compiled
                .iter()
                .find(|((t, p, o), _, _)| {
                    *t == document_type && *p == path && same_options(o, &key_options)
                })
                .map(|(_, cached_state, compiled)| (*cached_state, Arc::clone(compiled)))
        };
        let compiled = match cached {
            Some((cached_state, compiled)) if cached_state == state => compiled,
            _ => {
                let document = self.load_file(document_type, &path)?;
                Arc::new(document_type.compile_profile(&document, options)?)
            }
        };
        let mut caches = lock(&self.caches);
        if caches.generation == generation {
            let key: CacheKey = (document_type, path, key_options);
            caches.compiled.retain(|((t, p, o), _, _)| {
                !(*t == key.0 && *p == key.1 && same_options(o, &key.2))
            });
            caches.compiled.push((key, state, Arc::clone(&compiled)));
            let now = (self.clock)();
            caches.recent.insert(recent_key, Arc::clone(&compiled), now);
        }
        Ok(compiled)
    }

    /// `clear_cache`: drops compiled profiles of one type, or of all with `None`.
    pub fn clear_cache(&self, document_type: Option<DocumentType>) {
        let mut caches = lock(&self.caches);
        caches.recent.clear();
        caches.generation += 1;
        match document_type {
            None => caches.compiled.clear(),
            Some(document_type) => caches
                .compiled
                .retain(|((t, _, _), _, _)| *t != document_type),
        }
    }

    // --- the delegates of BatteryProfileSettings -------------------------------------

    /// `BatteryProfileSettings.save_profile(name)`.
    ///
    /// # Errors
    ///
    /// Those of [`Self::save`].
    pub fn save_profile(&self, name: &str, document: &Value) -> Result<Logged<PathBuf>, Error> {
        self.save(name, document)
    }

    /// `BatteryProfileSettings.load_profile(name)`.
    ///
    /// # Errors
    ///
    /// Those of [`Self::load`].
    pub fn load_profile(&self, name: &str) -> Result<Value, Error> {
        self.load(DocumentType::Battery, name)
    }

    /// `BatteryProfileSettings.from_profile_name(name, t_step, s_step)`.
    ///
    /// # Errors
    ///
    /// Those of [`Self::get`].
    pub fn from_profile_name(
        &self,
        name: &str,
        t_step: f64,
        s_step: f64,
    ) -> Result<Arc<Compiled>, Error> {
        self.get(
            DocumentType::Battery,
            name,
            &[("t_step".to_owned(), t_step), ("s_step".to_owned(), s_step)],
        )
    }

    /// `BatteryProfileSettings.from_json_file(path, t_step, s_step)`: not cached.
    ///
    /// # Errors
    ///
    /// Those of [`Self::load_file`] and [`compile_battery_profile`].
    pub fn from_json_file(
        &self,
        path: &Path,
        t_step: f64,
        s_step: f64,
    ) -> Result<Arc<Compiled>, Error> {
        let document = self.load_file(DocumentType::Battery, path)?;
        let profile =
            compile_battery_profile(&BatteryDocument::from_value(&document)?, t_step, s_step)?;
        Ok(Arc::new(Compiled::Battery(profile)))
    }
}

/// `PydanticBaseModel.model_dump_json(indent=2)` of a document: `json.dumps` of
/// `model_dump()` with an indent of 2, the text the store writes.
///
/// # Errors
///
/// The errors of pydantic's `model_dump` and of [`pyjson::dumps`].
pub fn dump_document(document: &Value) -> Result<String, Error> {
    let data = serialize::model_dump(document, &DumpOptions::default())
        .map_err(|error| Error::Undefined(format!("model_dump failed: {error}")))?;
    pyjson::dumps(&data, Some(2))
}
