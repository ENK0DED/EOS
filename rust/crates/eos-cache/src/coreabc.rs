//! `src/akkudoktoreos/core/coreabc.py`: the singletons of the process and their accessors.
//!
//! Python keeps this state in module globals (`_config_eos`, ...) and in class variables
//! (`SingletonMixin._instances`, `ConfigEOS._init_config_eos`); the port keeps it in one
//! [`Registry`]. The classes behind the accessors live in other crates, which register
//! their constructors ([`Registry::register`]) and agree with their callers on the type
//! behind a [`Handle`]. See `rust/PORTING.md`, "Design of the registry".

use std::any::{Any, TypeId, type_name};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

use eos_time::datetime::DateTime;
use eos_time::error::{Kind, PyError, PyResult};

use crate::log::{Level, LogRecord};

/// An object the registry hands out: what the reference's global holds.
pub type Handle = Arc<dyn Any + Send + Sync>;

/// The constructor of the class behind an accessor (`ConfigEOS()`, `Database()`, ...).
pub type Factory = Arc<dyn Fn(&Registry) -> PyResult<Handle> + Send + Sync>;

/// `get_ems().start_datetime` for a handle of the EMS (see [`Registry::register_ems_start`]).
pub type StartFn = Arc<dyn Fn(&Handle) -> PyResult<DateTime> + Send + Sync>;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The globals of `coreabc.py`, one per accessor.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Global {
    /// `_adapter_eos`, `get_adapter`, class `Adapter`.
    Adapter,
    /// `_config_eos`, `get_config`, class `ConfigEOS`.
    Config,
    /// `_database_eos`, `get_database`, class `Database`.
    Database,
    /// `_ems_eos`, `get_ems`, class `EnergyManagement`.
    Ems,
    /// `_measurement_eos`, `get_measurement`, class `Measurement`.
    Measurement,
    /// `_prediction_eos`, `get_prediction`, class `Prediction`.
    Prediction,
    /// `_resource_registry_eos`, `get_resource_registry`, class `ResourceRegistry`.
    ResourceRegistry,
}

impl Global {
    /// All globals, in the order of their declaration in `coreabc.py`.
    pub const ALL: [Global; 7] = [
        Global::Adapter,
        Global::Config,
        Global::Ems,
        Global::Database,
        Global::Measurement,
        Global::Prediction,
        Global::ResourceRegistry,
    ];

    fn index(self) -> usize {
        match self {
            Self::Adapter => 0,
            Self::Config => 1,
            Self::Ems => 2,
            Self::Database => 3,
            Self::Measurement => 4,
            Self::Prediction => 5,
            Self::ResourceRegistry => 6,
        }
    }

    /// The name in the `RuntimeError` of an access before init (`"EMS access before init."`).
    #[must_use]
    pub fn access_name(self) -> &'static str {
        match self {
            Self::Adapter => "Adapter",
            Self::Config => "Config",
            Self::Ems => "EMS",
            Self::Database => "Database",
            Self::Measurement => "Measurement",
            Self::Prediction => "Prediction",
            Self::ResourceRegistry => "ResourceRegistry",
        }
    }

    /// The name of the class the accessor constructs.
    #[must_use]
    pub fn class_name(self) -> &'static str {
        match self {
            Self::Adapter => "Adapter",
            Self::Config => "ConfigEOS",
            Self::Ems => "EnergyManagement",
            Self::Database => "Database",
            Self::Measurement => "Measurement",
            Self::Prediction => "Prediction",
            Self::ResourceRegistry => "ResourceRegistry",
        }
    }
}

/// The `init` argument of `get_config`: `bool` or `dict[str, bool]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConfigInit {
    /// `init=True` or `init=False`.
    Bool(bool),
    /// `init={"with_env_settings": False, ...}`, the entries in their order.
    Dict(Vec<(String, bool)>),
}

impl ConfigInit {
    /// `bool(init)`: an empty dict is false.
    #[must_use]
    pub fn truthy(&self) -> bool {
        match self {
            Self::Bool(value) => *value,
            Self::Dict(entries) => !entries.is_empty(),
        }
    }
}

impl From<bool> for ConfigInit {
    fn from(value: bool) -> Self {
        Self::Bool(value)
    }
}

/// A class that inherits `SingletonMixin`.
pub trait Singleton: Send + Sync + 'static + Sized {
    /// `cls.__name__`, for the message of [`Registry::reset_instance`].
    fn class_name() -> &'static str;

    /// The object `super().__new__(cls)` returns, before any `__init__` ran.
    ///
    /// It runs under the registry's lock and must not use the registry.
    fn blank() -> Self;
}

/// An instance of a singleton class: the object and its `_initialized` attribute.
#[derive(Debug)]
pub struct Instance<T> {
    initialized: AtomicBool,
    value: T,
}

impl<T> Instance<T> {
    /// A new object without `_initialized`.
    pub fn new(value: T) -> Self {
        Self {
            initialized: AtomicBool::new(false),
            value,
        }
    }

    /// `hasattr(self, "_initialized")`.
    pub fn is_initialized(&self) -> bool {
        self.initialized.load(Ordering::SeqCst)
    }

    /// `self._initialized = True`.
    pub fn mark_initialized(&self) {
        self.initialized.store(true, Ordering::SeqCst);
    }

    /// `SingletonMixin.__init__`: runs `base` (the `__init__` of the next class of the
    /// MRO with the arguments) and sets `_initialized`, unless it is set already.
    ///
    /// # Errors
    ///
    /// The error of `base`; `_initialized` stays unset then.
    pub fn mixin_init(&self, base: impl FnOnce(&T) -> PyResult<()>) -> PyResult<()> {
        if !self.is_initialized() {
            base(&self.value)?;
            self.mark_initialized();
        }
        Ok(())
    }
}

impl<T> std::ops::Deref for Instance<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.value
    }
}

/// `object.__init__(self, *args, **kwargs)` of a class whose `__new__` is overridden
/// (every `SingletonMixin` class): arguments raise.
///
/// # Errors
///
/// `TypeError: object.__init__() takes exactly one argument (the instance to
/// initialize)` if `has_arguments`.
pub fn object_init(has_arguments: bool) -> PyResult<()> {
    if has_arguments {
        return Err(PyError::type_error(
            "object.__init__() takes exactly one argument (the instance to initialize)",
        ));
    }
    Ok(())
}

type InSetupProbe = Arc<dyn Fn(&Registry) -> Option<Handle> + Send + Sync>;

/// The state of one EOS process that `coreabc.py` keeps in globals and class variables.
pub struct Registry {
    /// `SingletonMixin._lock`.
    singleton_lock: Mutex<()>,
    /// `SingletonMixin._instances`.
    instances: Mutex<HashMap<TypeId, Handle>>,
    /// Class variables, by their type (see [`Registry::class_vars`]).
    class_vars: Mutex<HashMap<TypeId, Handle>>,
    /// `_adapter_eos`, `_config_eos`, ... by [`Global::index`].
    globals: Mutex<[Option<Handle>; 7]>,
    factories: Mutex<[Option<Factory>; 7]>,
    /// `_config_eos_setup_running`.
    config_setup_running: AtomicBool,
    /// `ConfigEOS._instances.get(ConfigEOS)` with `_initialized` set.
    config_in_setup: Mutex<Option<InSetupProbe>>,
    /// `ConfigEOS._init_config_eos`.
    init_config_eos: Mutex<Vec<(String, bool)>>,
    /// `ConfigEOS._force_documentation_mode or sys._called_from_sphinx`.
    documentation_mode: AtomicBool,
    /// `_singletons_init_running`.
    singletons_init_running: AtomicBool,
    ems_start: Mutex<Option<StartFn>>,
    logs: Mutex<Vec<LogRecord>>,
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Registry").finish_non_exhaustive()
    }
}

impl Default for Registry {
    fn default() -> Self {
        Self::new()
    }
}

/// The default of `ConfigEOS._init_config_eos`.
pub const INIT_CONFIG_EOS_DEFAULT: [&str; 5] = [
    "with_init_settings",
    "with_env_settings",
    "with_dotenv_settings",
    "with_file_settings",
    "with_file_secret_settings",
];

impl Registry {
    /// A new process: no singletons, no constructors, documentation mode off.
    #[must_use]
    pub fn new() -> Self {
        Self {
            singleton_lock: Mutex::new(()),
            instances: Mutex::new(HashMap::new()),
            class_vars: Mutex::new(HashMap::new()),
            globals: Mutex::new(Default::default()),
            factories: Mutex::new(Default::default()),
            config_setup_running: AtomicBool::new(false),
            config_in_setup: Mutex::new(None),
            init_config_eos: Mutex::new(
                INIT_CONFIG_EOS_DEFAULT
                    .iter()
                    .map(|name| ((*name).to_owned(), true))
                    .collect(),
            ),
            documentation_mode: AtomicBool::new(false),
            singletons_init_running: AtomicBool::new(false),
            ems_start: Mutex::new(None),
            logs: Mutex::new(Vec::new()),
        }
    }

    // ------------------------------------------------------------ logging

    /// `logger.<level>(message)`.
    pub fn log(&self, level: Level, message: impl Into<String>) {
        lock(&self.logs).push(LogRecord {
            level,
            message: message.into(),
        });
    }

    /// The records logged since the last call, in their order.
    pub fn take_logs(&self) -> Vec<LogRecord> {
        std::mem::take(&mut *lock(&self.logs))
    }

    // ------------------------------------------------------------ SingletonMixin

    /// `SingletonMixin.__new__(cls)`: the instance of `T`, created blank on first use.
    pub fn singleton_new<T: Singleton>(&self) -> Arc<Instance<T>> {
        let key = TypeId::of::<Instance<T>>();
        if let Some(found) = self.find::<T>(key) {
            return found;
        }
        let _guard = lock(&self.singleton_lock);
        if let Some(found) = self.find::<T>(key) {
            return found;
        }
        let instance = Arc::new(Instance::new(T::blank()));
        let handle: Handle = instance.clone();
        lock(&self.instances).insert(key, handle);
        instance
    }

    fn find<T: Singleton>(&self, key: TypeId) -> Option<Arc<Instance<T>>> {
        let handle = lock(&self.instances).get(&key).cloned()?;
        handle.downcast::<Instance<T>>().ok()
    }

    /// `cls in SingletonMixin._instances`.
    pub fn has_instance<T: Singleton>(&self) -> bool {
        lock(&self.instances).contains_key(&TypeId::of::<Instance<T>>())
    }

    /// `cls.reset_instance()`: the next construction creates a new instance.
    pub fn reset_instance<T: Singleton>(&self) {
        // The instance drops after the locks: its `Drop` may use the registry.
        let removed = {
            let _guard = lock(&self.singleton_lock);
            lock(&self.instances).remove(&TypeId::of::<Instance<T>>())
        };
        if removed.is_some() {
            self.log(
                Level::Debug,
                format!("{} singleton instance has been reset.", T::class_name()),
            );
        }
    }

    /// The class variables `S` of a class (`CacheEnergyManagementStore.hit_count`, ...):
    /// created with their defaults on first use, shared by every user of the registry,
    /// and kept by [`Registry::reset_instance`], as class variables outlive instances.
    pub fn class_vars<S: Default + Send + Sync + 'static>(&self) -> Arc<S> {
        let key = TypeId::of::<S>();
        let found = lock(&self.class_vars).get(&key).cloned();
        let handle = match found {
            Some(handle) => handle,
            None => {
                // `S::default()` runs without the lock, and a value that lost the race
                // drops after it: both may use the registry.
                let created: Handle = Arc::new(S::default());
                let won = lock(&self.class_vars)
                    .entry(key)
                    .or_insert_with(|| created.clone())
                    .clone();
                drop(created);
                won
            }
        };
        // The entry of `TypeId::of::<S>()` holds an `S`.
        handle
            .downcast::<S>()
            .unwrap_or_else(|_| Arc::new(S::default()))
    }

    // ------------------------------------------------------------ registration

    /// Registers the constructor behind `global` (the class the accessor imports).
    pub fn register(&self, global: Global, factory: Factory) {
        // A replaced value drops after the lock (here and below): its `Drop` may use the
        // registry.
        let replaced = lock(&self.factories)[global.index()].replace(factory);
        drop(replaced);
    }

    /// Registers the constructor of the configuration and its singleton class `T`, whose
    /// instance `get_config` returns while `ConfigEOS()` runs, once it is initialized.
    pub fn register_config<T: Singleton>(&self, factory: Factory) {
        self.register(Global::Config, factory);
        let probe: InSetupProbe = Arc::new(|registry: &Registry| {
            let handle = lock(&registry.instances)
                .get(&TypeId::of::<Instance<T>>())
                .cloned()?;
            let instance = handle.clone().downcast::<Instance<T>>().ok()?;
            instance.is_initialized().then_some(handle)
        });
        let replaced = lock(&self.config_in_setup).replace(probe);
        drop(replaced);
    }

    /// Registers `get_ems().start_datetime` for [`Registry::ems_start_datetime`].
    pub fn register_ems_start(&self, start: StartFn) {
        let replaced = lock(&self.ems_start).replace(start);
        drop(replaced);
    }

    /// Sets `ConfigEOS._force_documentation_mode or sys._called_from_sphinx`.
    pub fn set_documentation_mode(&self, on: bool) {
        self.documentation_mode.store(on, Ordering::SeqCst);
    }

    /// `ConfigEOS.documentation_mode()`, also `coreabc.documentation_mode()`.
    pub fn documentation_mode(&self) -> bool {
        self.documentation_mode.load(Ordering::SeqCst)
    }

    /// `ConfigEOS._init_config_eos`: the dict the last `get_config(init={...})` gave, else
    /// the default (every source enabled).
    pub fn init_config_eos(&self) -> Vec<(String, bool)> {
        lock(&self.init_config_eos).clone()
    }

    // ------------------------------------------------------------ accessors

    fn construct(&self, global: Global) -> PyResult<Handle> {
        let factory = lock(&self.factories)[global.index()].clone();
        let Some(factory) = factory else {
            return Err(PyError::new(
                Kind::NotImplementedError,
                format!(
                    "Not ported: no constructor of {} is registered",
                    global.class_name()
                ),
            ));
        };
        factory(self)
    }

    /// The global of `global` without creating it (`_config_eos`, ...).
    pub fn current_global(&self, global: Global) -> Option<Handle> {
        lock(&self.globals)[global.index()].clone()
    }

    /// `get_adapter(init)`, `get_database(init)`, `get_ems(init)`, `get_measurement(init)`,
    /// `get_prediction(init)`, `get_resource_registry(init)`; for [`Global::Config`]
    /// `get_config(init)`.
    ///
    /// # Errors
    ///
    /// `RuntimeError: <name> access before init.` without `init` outside documentation
    /// mode, or the error of the constructor (the global stays unset).
    pub fn get(&self, global: Global, init: bool) -> PyResult<Handle> {
        if global == Global::Config {
            return self.get_config(&ConfigInit::Bool(init));
        }
        if let Some(handle) = self.current_global(global) {
            return Ok(handle);
        }
        if !init && !self.documentation_mode() {
            return Err(PyError::new(
                Kind::RuntimeError,
                format!("{} access before init.", global.access_name()),
            ));
        }
        let handle = self.construct(global)?;
        let replaced = lock(&self.globals)[global.index()].replace(handle.clone());
        drop(replaced);
        Ok(handle)
    }

    /// `get_config(init)`.
    ///
    /// # Errors
    ///
    /// `RuntimeError: Config access before its settings are loaded.` while `ConfigEOS()`
    /// runs and before it is initialized, `RuntimeError: Config access before init.`
    /// for a false `init` outside documentation mode, or the error of `ConfigEOS()`.
    pub fn get_config(&self, init: &ConfigInit) -> PyResult<Handle> {
        if let Some(handle) = self.current_global(Global::Config) {
            return Ok(handle);
        }
        if self.config_setup_running.load(Ordering::SeqCst) {
            let probe = lock(&self.config_in_setup).clone();
            if let Some(handle) = probe.and_then(|probe| probe(self)) {
                return Ok(handle);
            }
            return Err(PyError::new(
                Kind::RuntimeError,
                "Config access before its settings are loaded.",
            ));
        }
        if !init.truthy() && !self.documentation_mode() {
            return Err(PyError::new(
                Kind::RuntimeError,
                "Config access before init.",
            ));
        }
        if let ConfigInit::Dict(entries) = init {
            let replaced = std::mem::replace(&mut *lock(&self.init_config_eos), entries.clone());
            drop(replaced);
        }
        self.config_setup_running.store(true, Ordering::SeqCst);
        // `try: _config_eos = ConfigEOS() finally: _config_eos_setup_running = False`:
        // the configuration is published before the flag is cleared.
        let constructed = self.construct(Global::Config);
        if let Ok(handle) = &constructed {
            let replaced = lock(&self.globals)[Global::Config.index()].replace(handle.clone());
            drop(replaced);
        }
        self.config_setup_running.store(false, Ordering::SeqCst);
        constructed
    }

    /// [`Registry::get`] with the handle downcast to `T`.
    ///
    /// # Errors
    ///
    /// Those of [`Registry::get`]; `NotImplementedError` if the handle is no `T`.
    pub fn get_as<T: Any + Send + Sync>(&self, global: Global, init: bool) -> PyResult<Arc<T>> {
        downcast(global, self.get(global, init)?)
    }

    /// [`Registry::get_config`] with the handle downcast to `T`.
    ///
    /// # Errors
    ///
    /// Those of [`Registry::get_config`]; `NotImplementedError` if the handle is no `T`.
    pub fn get_config_as<T: Any + Send + Sync>(&self, init: &ConfigInit) -> PyResult<Arc<T>> {
        downcast(Global::Config, self.get_config(init)?)
    }

    /// `config_initialized()`.
    pub fn config_initialized(&self) -> bool {
        self.current_global(Global::Config).is_some()
    }

    /// `StartMixin.ems_start_datetime`: `get_ems().start_datetime`.
    ///
    /// # Errors
    ///
    /// Those of `get_ems()` and of the start of the EMS; `NotImplementedError` if no
    /// start is registered.
    pub fn ems_start_datetime(&self) -> PyResult<DateTime> {
        let ems = self.get(Global::Ems, false)?;
        let start = lock(&self.ems_start).clone();
        let Some(start) = start else {
            return Err(PyError::new(
                Kind::NotImplementedError,
                "Not ported: no start_datetime of EnergyManagement is registered",
            ));
        };
        start(&ems)
    }

    /// `singletons_init()`: creates the missing globals in the order configuration,
    /// adapter, database, EMS, measurement, prediction, resource registry. A call while
    /// one runs returns at once.
    ///
    /// # Errors
    ///
    /// The first error of a constructor; the globals after it stay unset.
    pub fn singletons_init(&self) -> PyResult<()> {
        if self.singletons_init_running.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        let outcome = (|| {
            for global in [
                Global::Config,
                Global::Adapter,
                Global::Database,
                Global::Ems,
                Global::Measurement,
                Global::Prediction,
                Global::ResourceRegistry,
            ] {
                if self.current_global(global).is_none() {
                    self.get(global, true)?;
                }
            }
            Ok(())
        })();
        self.singletons_init_running.store(false, Ordering::SeqCst);
        outcome
    }
}

fn downcast<T: Any + Send + Sync>(global: Global, handle: Handle) -> PyResult<Arc<T>> {
    handle.downcast::<T>().map_err(|_| {
        PyError::new(
            Kind::NotImplementedError,
            format!(
                "Not ported: the registered {} is no {}",
                global.class_name(),
                type_name::<T>()
            ),
        )
    })
}

// ---------------------------------------------------------------- the current registry

thread_local! {
    static CURRENT: RefCell<Option<Arc<Registry>>> = const { RefCell::new(None) };
}

fn process_registry() -> Arc<Registry> {
    static PROCESS: OnceLock<Arc<Registry>> = OnceLock::new();
    PROCESS.get_or_init(|| Arc::new(Registry::new())).clone()
}

/// The registry of this thread: the one [`with_registry`] set, else that of the process.
#[must_use]
pub fn current() -> Arc<Registry> {
    CURRENT
        .with(|current| current.borrow().clone())
        .unwrap_or_else(process_registry)
}

/// Runs `f` with `registry` as the registry of this thread, restoring the previous one.
pub fn with_registry<R>(registry: Arc<Registry>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<Arc<Registry>>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let previous = self.0.take();
            CURRENT.with(|current| *current.borrow_mut() = previous);
        }
    }
    let previous = CURRENT.with(|current| current.borrow_mut().replace(registry));
    let _restore = Restore(previous);
    f()
}

/// `get_adapter(init)` of the current registry.
///
/// # Errors
///
/// See [`Registry::get`].
pub fn get_adapter(init: bool) -> PyResult<Handle> {
    current().get(Global::Adapter, init)
}

/// `get_config(init)` of the current registry.
///
/// # Errors
///
/// See [`Registry::get_config`].
pub fn get_config(init: &ConfigInit) -> PyResult<Handle> {
    current().get_config(init)
}

/// `get_database(init)` of the current registry.
///
/// # Errors
///
/// See [`Registry::get`].
pub fn get_database(init: bool) -> PyResult<Handle> {
    current().get(Global::Database, init)
}

/// `get_ems(init)` of the current registry.
///
/// # Errors
///
/// See [`Registry::get`].
pub fn get_ems(init: bool) -> PyResult<Handle> {
    current().get(Global::Ems, init)
}

/// `get_measurement(init)` of the current registry.
///
/// # Errors
///
/// See [`Registry::get`].
pub fn get_measurement(init: bool) -> PyResult<Handle> {
    current().get(Global::Measurement, init)
}

/// `get_prediction(init)` of the current registry.
///
/// # Errors
///
/// See [`Registry::get`].
pub fn get_prediction(init: bool) -> PyResult<Handle> {
    current().get(Global::Prediction, init)
}

/// `get_resource_registry(init)` of the current registry.
///
/// # Errors
///
/// See [`Registry::get`].
pub fn get_resource_registry(init: bool) -> PyResult<Handle> {
    current().get(Global::ResourceRegistry, init)
}

/// `config_initialized()` of the current registry.
#[must_use]
pub fn config_initialized() -> bool {
    current().config_initialized()
}

/// `documentation_mode()` of the current registry.
#[must_use]
pub fn documentation_mode() -> bool {
    current().documentation_mode()
}

/// `singletons_init()` of the current registry.
///
/// # Errors
///
/// See [`Registry::singletons_init`].
pub fn singletons_init() -> PyResult<()> {
    current().singletons_init()
}

// ---------------------------------------------------------------- the mixins

/// `ConfigMixin`: `self.config` is `get_config()` (no init).
pub trait ConfigMixin {
    /// `cls.config`, downcast to the configuration type `C`.
    ///
    /// # Errors
    ///
    /// See [`Registry::get_config_as`].
    fn config<C: Any + Send + Sync>() -> PyResult<Arc<C>> {
        current().get_config_as::<C>(&ConfigInit::Bool(false))
    }
}

/// `AdapterMixin`: `self.adapter` is `get_adapter()`.
pub trait AdapterMixin {
    /// `cls.adapter`, downcast to `A`.
    ///
    /// # Errors
    ///
    /// See [`Registry::get_as`].
    fn adapter<A: Any + Send + Sync>() -> PyResult<Arc<A>> {
        current().get_as::<A>(Global::Adapter, false)
    }
}

/// `MeasurementMixin`: `self.measurement` is `get_measurement()`.
pub trait MeasurementMixin {
    /// `cls.measurement`, downcast to `M`.
    ///
    /// # Errors
    ///
    /// See [`Registry::get_as`].
    fn measurement<M: Any + Send + Sync>() -> PyResult<Arc<M>> {
        current().get_as::<M>(Global::Measurement, false)
    }
}

/// `PredictionMixin`: `self.prediction` is `get_prediction()`.
pub trait PredictionMixin {
    /// `cls.prediction`, downcast to `P`.
    ///
    /// # Errors
    ///
    /// See [`Registry::get_as`].
    fn prediction<P: Any + Send + Sync>() -> PyResult<Arc<P>> {
        current().get_as::<P>(Global::Prediction, false)
    }
}

/// `EnergyManagementSystemMixin`: `self.ems` is `get_ems()`.
pub trait EnergyManagementSystemMixin {
    /// `cls.ems`, downcast to `E`.
    ///
    /// # Errors
    ///
    /// See [`Registry::get_as`].
    fn ems<E: Any + Send + Sync>() -> PyResult<Arc<E>> {
        current().get_as::<E>(Global::Ems, false)
    }
}

/// `DatabaseMixin`: `self.database` is `get_database()`.
pub trait DatabaseMixin {
    /// `cls.database`, downcast to `D`.
    ///
    /// # Errors
    ///
    /// See [`Registry::get_as`].
    fn database<D: Any + Send + Sync>() -> PyResult<Arc<D>> {
        current().get_as::<D>(Global::Database, false)
    }
}

/// `StartMixin`: an [`EnergyManagementSystemMixin`] with `ems_start_datetime`.
pub trait StartMixin: EnergyManagementSystemMixin {
    /// `cls.ems_start_datetime`.
    ///
    /// # Errors
    ///
    /// See [`Registry::ems_start_datetime`].
    fn ems_start_datetime() -> PyResult<DateTime> {
        current().ems_start_datetime()
    }
}
