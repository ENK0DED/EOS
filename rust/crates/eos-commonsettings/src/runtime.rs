//! What the settings models read from outside the model: the process environment, the
//! configuration (`SettingsBaseModel.config`), the energy management (`get_ems()`), the user
//! database, the host lookup, the file system and the log.
//!
//! In Python these are module globals and class variables that every model reads at the
//! moment it validates or computes a field. The port keeps one process-wide [`Runtime`] with
//! a trait object for each, read by the validators and computed fields of the classes of
//! this crate. [`Runtime::system`] is what a plain EOS process reads; [`install`] replaces it
//! (the configuration sets `SettingsBaseModel.config`), [`scoped`] replaces it for the length
//! of a closure (the replays of the golden cases): nested on one thread, one thread at a
//! time.

use std::ffi::OsString;
use std::sync::{Arc, Condvar, Mutex, PoisonError, RwLock};
use std::thread::ThreadId;

use eos_pydantic::value::{PyErrorValue, Value};

/// `os.environ`: the variables of the process.
pub trait Environment: Send + Sync {
    /// `os.environ.get(name)`: the value of a variable, `None` where it is not set.
    fn get(&self, name: &str) -> Option<OsString>;

    /// `name in os.environ`.
    fn contains(&self, name: &str) -> bool {
        self.get(name).is_some()
    }
}

/// The environment of the process (`std::env::var_os`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ProcessEnvironment;

impl Environment for ProcessEnvironment {
    fn get(&self, name: &str) -> Option<OsString> {
        std::env::var_os(name)
    }
}

/// A fixed set of variables, for a caller that runs the models with another environment.
#[derive(Debug, Clone, Default)]
pub struct FixedEnvironment(pub Vec<(String, OsString)>);

impl Environment for FixedEnvironment {
    fn get(&self, name: &str) -> Option<OsString> {
        self.0
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    }
}

/// `SettingsBaseModel.config`: what the settings models read of the configuration EOS
/// (`ConfigEOS`, `config/config.py`).
///
/// WAITING (eos-cache): the configuration and the registry of `core/coreabc.py` are ported
/// in other packages; until they are, the caller that owns the configuration implements this.
pub trait SettingsConfig: Send + Sync {
    /// Directory for device profiles in this configuration, when available.
    fn data_folder_path(&self) -> Option<std::path::PathBuf> {
        None
    }

    /// `config.general.data_output_path`: a `pathlib.Path` value
    /// (`eos_pydantic::ext::PathObject`), `None`, or the exception the access raises.
    ///
    /// # Errors
    ///
    /// The exception of the attribute access (an `AttributeError` of a configuration that
    /// is not set up).
    fn data_output_path(&self) -> Result<Value, PyErrorValue>;

    /// `config.general`: the general settings themselves, `None` where there are none.
    fn general(&self) -> Option<Value> {
        None
    }

    /// `config.general.timezone`: the zone of the site, `None` without coordinates.
    ///
    /// # Errors
    ///
    /// The `ValueError` of the location lookup.
    fn timezone(&self) -> Result<Option<String>, PyErrorValue> {
        Ok(None)
    }
}

/// What the models ask the file system: `os.path.exists("/.dockerenv")` of
/// `runtime_environment`.
pub trait FileSystem: Send + Sync {
    /// `os.path.exists(path)`: `false` also where `stat` fails for another reason.
    fn exists(&self, path: &str) -> bool;
}

/// The file system of the process (`Path::exists`, which takes every error of `stat` for
/// "no", as `os.path.exists` does).
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemFileSystem;

impl FileSystem for SystemFileSystem {
    fn exists(&self, path: &str) -> bool {
        std::path::Path::new(path).exists()
    }
}

/// loguru's `logger`: where the log records of the models go.
pub trait LogSink: Send + Sync {
    /// One record: the level name (`WARNING`) and the formatted message.
    fn log(&self, level: &str, message: &str);
}

/// A sink that drops every record (the default: the logging set-up of EOS is another
/// package, which installs its sink).
#[derive(Debug, Clone, Copy, Default)]
pub struct DiscardLog;

impl LogSink for DiscardLog {
    fn log(&self, _level: &str, _message: &str) {}
}

/// What the settings models read from outside the model.
#[derive(Clone)]
pub struct Runtime {
    /// `os.environ`.
    pub environment: Arc<dyn Environment>,
    /// `SettingsBaseModel.config`; `None` is the class variable's default `None`.
    pub config: Option<Arc<dyn SettingsConfig>>,
    /// `documentation_mode()` of `core/coreabc.py` (`ConfigEOS.documentation_mode()`).
    // WAITING (eos-cache): the flag of the configuration singleton.
    pub documentation_mode: bool,
    /// `get_ems()`; `None` where it raises (no EMS yet).
    pub ems: Option<Arc<dyn EnergyManagement>>,
    /// `socket.gethostbyname`.
    pub hosts: Arc<dyn HostLookup>,
    /// `pwd.getpwnam`.
    pub users: Arc<dyn UserDatabase>,
    /// loguru's `logger`.
    pub log: Arc<dyn LogSink>,
    /// `os.path.exists`.
    pub files: Arc<dyn FileSystem>,
}

impl Runtime {
    /// The runtime of a plain process: its environment, no configuration, no log sink.
    #[must_use]
    pub fn system() -> Self {
        Self {
            environment: Arc::new(ProcessEnvironment),
            config: None,
            documentation_mode: false,
            ems: None,
            hosts: Arc::new(SystemHostLookup),
            users: Arc::new(SystemUserDatabase),
            log: Arc::new(DiscardLog),
            files: Arc::new(SystemFileSystem),
        }
    }
}

impl std::fmt::Debug for Runtime {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runtime")
            .field("config", &self.config.is_some())
            .finish_non_exhaustive()
    }
}

/// The energy management singleton (`get_ems()` of `core/coreabc.py`), as far as the
/// settings read it.
// WAITING (eos-cache): the EMS singleton and `OptimizationSolution` with its data frame.
pub trait EnergyManagement: Send + Sync {
    /// `ems.optimization_solution()`: `None` without a solution, else the column names of
    /// `solution.solution.to_dataframe()` in their order.
    ///
    /// # Errors
    ///
    /// The exception the EMS raises; the computed field `keys` lets it propagate.
    fn optimization_solution_columns(&self) -> Result<Option<Vec<String>>, PyErrorValue>;
}

/// `socket.gethostbyname(name)`: the IPv4 address of a host name.
pub trait HostLookup: Send + Sync {
    /// The address as text (`"127.0.0.1"`).
    ///
    /// # Errors
    ///
    /// `UnicodeEncodeError` of the codec idna, `gaierror` of an unknown name (`[Errno -2]
    /// Name or service not known`).
    fn gethostbyname(&self, name: &str) -> Result<String, PyErrorValue>;
}

/// An exception of the class `class` with the message `message`.
fn exception(class: &str, message: impl Into<String>) -> PyErrorValue {
    PyErrorValue {
        class: class.to_owned(),
        message: message.into(),
    }
}

/// `name.encode("idna")` of an ASCII name (the fast path of `encodings/idna.py`): every
/// label but the last must be non-empty, every label shorter than 64 characters.
///
/// # Errors
///
/// `UnicodeEncodeError` with the position of the label, as the codec gives it.
pub fn idna_encode_ascii(name: &str) -> Result<(), PyErrorValue> {
    let labels: Vec<&str> = name.split('.').collect();
    let offset = |i: usize| labels[..i].iter().map(|l| l.len()).sum::<usize>() + i;
    if !name.is_empty() {
        for (i, label) in labels[..labels.len() - 1].iter().enumerate() {
            if label.is_empty() {
                let at = offset(i);
                let code = name.as_bytes()[at];
                return Err(exception(
                    "UnicodeEncodeError",
                    format!(
                        "'idna' codec can't encode character '\\x{code:02x}' in position {at}: \
                         label empty"
                    ),
                ));
            }
        }
        for (i, label) in labels.iter().enumerate() {
            if label.len() >= 64 {
                let at = offset(i);
                return Err(exception(
                    "UnicodeEncodeError",
                    format!(
                        "'idna' codec can't encode characters in position {at}-{}: label too long",
                        at + label.len() - 1
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// The lookup of the operating system (`getaddrinfo` through the standard library), for
/// ASCII names, as CPython's `socket_gethostbyname` and `setipaddr` handle them: the codec
/// idna first (`label empty`, `label too long`), then the `TypeError` of a NUL character,
/// `0.0.0.0` for the empty name, `255.255.255.255` for `<broadcast>`, else the first IPv4
/// address of the resolver.
///
/// A name with a character beyond ASCII is the typed error `Unported`: Python encodes it
/// with the codec idna (nameprep over the Unicode 3.2.0 database, punycode), which maps
/// `localhoſt` to `localhost` and `１２７.０.０.１` to `127.0.0.1` and raises
/// `UnicodeEncodeError` for a label that is too long after nameprep; that codec is not
/// ported.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemHostLookup;

impl HostLookup for SystemHostLookup {
    fn gethostbyname(&self, name: &str) -> Result<String, PyErrorValue> {
        use std::net::{SocketAddr, ToSocketAddrs};
        if !name.is_ascii() {
            return Err(exception(
                "Unported",
                format!("gethostbyname of {}", eos_time::pystr::repr(name)),
            ));
        }
        idna_encode_ascii(name)?;
        if name.contains('\0') {
            return Err(exception(
                "TypeError",
                "gethostbyname() argument 1 must be encoded string without null bytes, not str",
            ));
        }
        if name.is_empty() {
            return Ok("0.0.0.0".to_owned());
        }
        if name == "<broadcast>" {
            return Ok("255.255.255.255".to_owned());
        }
        let unknown = || exception("gaierror", "[Errno -2] Name or service not known");
        let addresses = (name, 0).to_socket_addrs().map_err(|_| unknown())?;
        addresses
            .filter_map(|address| match address {
                SocketAddr::V4(v4) => Some(v4.ip().to_string()),
                SocketAddr::V6(_) => None,
            })
            .next()
            .ok_or_else(unknown)
    }
}

/// `pwd.getpwnam(name)`: whether the user exists.
pub trait UserDatabase: Send + Sync {
    /// `Ok` for a user of the database.
    ///
    /// # Errors
    ///
    /// `KeyError` (`getpwnam(): name not found: '<name>'`) for an unknown user,
    /// `ValueError` (`embedded null byte`) for a name with a NUL character.
    fn getpwnam(&self, name: &str) -> Result<(), PyErrorValue>;
}

/// The users of `/etc/passwd`. Python asks the name service switch, which may know users
/// of other sources (LDAP, systemd); the port reads the file only.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemUserDatabase;

impl UserDatabase for SystemUserDatabase {
    fn getpwnam(&self, name: &str) -> Result<(), PyErrorValue> {
        if name.contains('\0') {
            return Err(exception("ValueError", "embedded null byte"));
        }
        let found = std::fs::read_to_string("/etc/passwd").is_ok_and(|passwd| {
            passwd
                .lines()
                .any(|line| line.split(':').next() == Some(name) && !name.is_empty())
        });
        if found {
            Ok(())
        } else {
            // `str(KeyError(message))` is the `repr` of the message.
            let message = format!(
                "getpwnam(): name not found: {}",
                eos_time::pystr::repr(name)
            );
            Err(exception("KeyError", eos_time::pystr::repr(&message)))
        }
    }
}

/// The runtime of the process; `None` until one is installed.
static CURRENT: RwLock<Option<Arc<Runtime>>> = RwLock::new(None);

/// The thread inside [`scoped`] and how deep its scopes nest; `None` while no closure of
/// `scoped` runs.
static OWNER: Mutex<Option<(ThreadId, usize)>> = Mutex::new(None);

/// Signalled when the outermost scope of the owning thread ends.
static FREE: Condvar = Condvar::new();

/// Returns the runtime the models read now.
#[must_use]
pub fn current() -> Arc<Runtime> {
    let guard = CURRENT.read().unwrap_or_else(PoisonError::into_inner);
    match &*guard {
        Some(runtime) => Arc::clone(runtime),
        None => Arc::new(Runtime::system()),
    }
}

/// Makes `runtime` the runtime of the process and returns the one it replaces.
pub fn install(runtime: Runtime) -> Arc<Runtime> {
    let mut guard = CURRENT.write().unwrap_or_else(PoisonError::into_inner);
    let previous = guard.take().unwrap_or_else(|| Arc::new(Runtime::system()));
    *guard = Some(Arc::new(runtime));
    previous
}

/// Puts the runtime back when the closure of [`scoped`] ends, also by a panic.
struct Restore(Option<Arc<Runtime>>);

impl Drop for Restore {
    fn drop(&mut self) {
        let mut guard = CURRENT.write().unwrap_or_else(PoisonError::into_inner);
        *guard = self.0.take();
    }
}

/// The ownership of the scope by the current thread, for one level of nesting; given up
/// when the closure of [`scoped`] ends, also by a panic.
struct Owned;

impl Owned {
    /// Waits until no other thread is inside a scope, then takes (or deepens) the scope.
    fn take() -> Self {
        let me = std::thread::current().id();
        let mut owner = OWNER.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            match &mut *owner {
                None => {
                    *owner = Some((me, 1));
                    return Self;
                }
                Some((thread, depth)) if *thread == me => {
                    *depth += 1;
                    return Self;
                }
                Some(_) => owner = FREE.wait(owner).unwrap_or_else(PoisonError::into_inner),
            }
        }
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        let mut owner = OWNER.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some((_, depth)) = &mut *owner {
            *depth -= 1;
            if *depth == 0 {
                *owner = None;
                FREE.notify_all();
            }
        }
    }
}

/// Runs `f` with `runtime` installed and puts the previous runtime back afterwards, also
/// when `f` panics. Scopes nest on one thread (the inner runtime replaces the outer one
/// until the inner closure ends); the scopes of other threads wait until the outermost
/// scope of the thread inside one ends.
pub fn scoped<T>(runtime: Runtime, f: impl FnOnce() -> T) -> T {
    // Declared first, dropped last: the runtime is back before another thread enters.
    let _owned = Owned::take();
    let previous = {
        let mut guard = CURRENT.write().unwrap_or_else(PoisonError::into_inner);
        guard.replace(Arc::new(runtime))
    };
    let _restore = Restore(previous);
    f()
}

thread_local! {
    /// `_validated_general` of `config/configabc.py`: the general settings of the
    /// configuration being validated on this thread, the innermost last.
    static VALIDATED_GENERAL: std::cell::RefCell<Vec<Option<Arc<dyn SettingsConfig>>>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Takes the general settings of [`validating_with`] back, also after a panic.
struct Validated;

impl Drop for Validated {
    fn drop(&mut self) {
        VALIDATED_GENERAL.with_borrow_mut(|stack| {
            stack.pop();
        });
    }
}

/// `validating_with(general)` of `config/configabc.py`: runs `f` while times without a zone
/// are read in the zone of these general settings ([`site_timezone`]). The configuration in
/// use still has the former ones.
pub fn validating_with<T>(general: Option<Arc<dyn SettingsConfig>>, f: impl FnOnce() -> T) -> T {
    VALIDATED_GENERAL.with_borrow_mut(|stack| stack.push(general));
    let _validated = Validated;
    f()
}

/// The zone `to_site_datetime` of `config/configabc.py` reads a time without a zone in: that
/// of the general settings being validated, else of the configuration in use; `UTC` for a
/// site without coordinates, `None` (the zone of the host) without any configuration.
///
/// # Errors
///
/// The `ValueError` of the location lookup.
pub fn site_timezone() -> Result<Option<String>, PyErrorValue> {
    let validated = VALIDATED_GENERAL.with_borrow(|stack| stack.last().cloned().flatten());
    match validated.or_else(|| current().config.clone()) {
        None => Ok(None),
        Some(general) => general
            .timezone()
            .map(|zone| Some(zone.unwrap_or_else(|| "UTC".to_owned()))),
    }
}

/// `logger.<level>(message)` on the sink of the current runtime.
pub fn log(level: &str, message: &str) {
    current().log.log(level, message);
}
