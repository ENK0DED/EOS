//! The golden form of pydantic's values and outcomes (`parity/pydanticcodec.py`), the
//! runtime of a recorded call (`parity/targets/commonsettings.py:_runtime`) and the
//! replays of the recorded functions of that target.
//!
//! The codec and the outcomes follow `eos-pydantic/tests/common/mod.rs`, without the
//! stand-in types of that crate.

#![allow(dead_code)] // each test file uses some of them

pub mod describe;

use std::collections::HashMap;
use std::ffi::OsString;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use eos_commonsettings::runtime::{
    self, EnergyManagement, FileSystem, FixedEnvironment, HostLookup, LogSink, Runtime,
    SettingsConfig, UserDatabase,
};
use eos_commonsettings::{
    configabc, dashsettings, emsettings, logsettings, optimization, searchsettings, server, utils,
};
use eos_coremodel::pydantic::{DumpArgs, model_dump, model_dump_json};
use eos_coremodel::pyjson::Indent;
use eos_parity::{Call, Case, Error, Map, Report, Value as Golden};
use eos_pydantic::errors::ValidationError;
use eos_pydantic::ext::PathObject;
use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::schema::ModelClass;
use eos_pydantic::serialize::{self, DumpOptions};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{
    Dict, EnumClass, EnumKind, Int, ModelInstance, PyErrorValue, Value, py_set,
};
use num_bigint::BigInt;

/// The classes a case names.
#[derive(Default)]
pub struct Registry {
    /// The model classes by name.
    pub models: HashMap<String, Arc<ModelClass>>,
    /// The enum classes by name.
    pub enums: HashMap<String, Arc<EnumClass>>,
}

impl Registry {
    /// Returns the model class of the given name.
    pub fn model(&self, name: &str) -> &Arc<ModelClass> {
        self.models
            .get(name)
            .unwrap_or_else(|| panic!("no model {name}"))
    }
}

/// The runtime of the recorder outside a call: an empty environment, no configuration and
/// the stand-ins of the target (`runtime_of(None)`).
pub fn plain_runtime() -> Runtime {
    runtime_of(None).0
}

/// The classes of the crate, built once in [`plain_runtime`] (the recorder imports the
/// modules in an empty environment), whichever test and runtime asks first.
///
/// The classes read the environment while they are built (the description of the EMS
/// mode states its default). The classes are built inside a scope of `plain_runtime`,
/// which waits for the scopes of other threads and nests in a scope of this thread; only
/// the thread inside the scope builds, so no thread waits for the build while it holds
/// the scope.
pub fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    if let Some(registry) = REGISTRY.get() {
        return registry;
    }
    runtime::scoped(plain_runtime(), || REGISTRY.get_or_init(build_registry))
}

/// The classes of the crate.
fn build_registry() -> Registry {
    {
        let mut registry = Registry::default();
        for class in [
            configabc::settings_base_model(),
            emsettings::energy_management_common_settings(),
            logsettings::logging_common_settings(),
            utils::utils_common_settings(),
            searchsettings::search_common_settings(),
            optimization::optimization_common_settings(),
            server::server_common_settings(),
            dashsettings::eosdash_plan_settings(),
            dashsettings::eosdash_common_settings(),
        ] {
            registry
                .models
                .insert(class.name.clone(), Arc::clone(class));
        }
        for class in [
            configabc::config_save_mode(),
            configabc::config_scope(),
            emsettings::energy_management_mode(),
            searchsettings::search_effort(),
            optimization::terminal_value_mode(),
            optimization::grid_interpolator_backend(),
        ] {
            registry.enums.insert(class.name.clone(), Arc::clone(class));
        }
        // The enums of the inputs of the target (`PortNumber`, `HostText`).
        for class in [
            EnumClass::new(
                "PortNumber",
                EnumKind::IntEnum,
                vec![
                    ("PORT", Value::from(8503_i64)),
                    ("LOW", Value::from(80_i64)),
                ],
            ),
            EnumClass::new(
                "HostText",
                EnumKind::StrMixin,
                ["BAD", "LOCAL", "LEVEL", "INFO", "IPV6", "IPV4"]
                    .into_iter()
                    .zip([
                        "bad host",
                        "localhost",
                        "notalevel",
                        "info",
                        "::1",
                        "127.0.0.1",
                    ])
                    .map(|(name, text)| (name, Value::from(text)))
                    .collect(),
            ),
        ] {
            registry.enums.insert(class.name.clone(), class);
        }
        registry
    }
}

/// An exception other than `ValidationError`, for comparing with a recorded raise.
#[derive(Debug)]
pub struct Raised {
    pub class: String,
    pub message: String,
}

impl std::fmt::Display for Raised {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl eos_numeric::PyException for Raised {
    fn class_name(&self) -> &'static str {
        eos_coremodel::error::class_name(&self.class)
    }
}

impl From<&PyErrorValue> for Raised {
    fn from(error: &PyErrorValue) -> Self {
        Self {
            class: error.class.clone(),
            message: error.message.clone(),
        }
    }
}

impl From<&eos_coremodel::error::PyError> for Raised {
    fn from(error: &eos_coremodel::error::PyError) -> Self {
        Self {
            class: error.class.to_owned(),
            message: error.message.clone(),
        }
    }
}

// --------------------------------------------------------------------------------------
// Decoding and encoding
// --------------------------------------------------------------------------------------

/// Returns the value of an encoded input.
pub fn decode(golden: &Golden) -> Value {
    let registry = registry();
    match golden {
        Golden::Null => Value::None,
        Golden::Bool(b) => Value::Bool(*b),
        Golden::Int(int) => Value::from(*int),
        Golden::Float(float) => Value::Float(*float),
        Golden::Str(text) => Value::Str(text.clone()),
        Golden::Bytes(bytes) => Value::Bytes(bytes.clone()),
        Golden::Map(map) => Value::Dict(Dict::from_str_pairs(
            map.iter().map(|(k, v)| (k.clone(), decode(v))).collect(),
        )),
        Golden::List(items) => {
            let Some((Golden::Str(tag), items)) = items.split_first() else {
                panic!("an untagged list in a golden value");
            };
            let all = |items: &[Golden]| items.iter().map(decode).collect::<Vec<_>>();
            match tag.as_str() {
                "int" => Value::Int(Int::from_big(
                    items[0]
                        .as_str()
                        .expect("decimal")
                        .parse::<BigInt>()
                        .expect("an int"),
                )),
                "list" => Value::List(all(items)),
                "tuple" => Value::Tuple(all(items)),
                "set" => Value::Set(py_set(all(items))),
                "frozenset" => Value::FrozenSet(py_set(all(items))),
                "dict" => {
                    let mut dict = Dict::new();
                    for pair in items {
                        let pair = pair.as_list().expect("a pair");
                        dict.insert(decode(&pair[0]), decode(&pair[1]));
                    }
                    Value::Dict(dict)
                }
                "enum" => {
                    let class = &registry.enums[items[0].as_str().expect("class")];
                    class.member(items[1].as_str().expect("member"))
                }
                "path" => {
                    let concrete = items[0].as_str().expect("class") != "PurePosixPath";
                    PathObject::new(items[1].as_str().expect("path"), concrete).value()
                }
                "model" => {
                    let class = registry.model(items[0].as_str().expect("class"));
                    let dict = items[1]
                        .as_map()
                        .expect("a dict")
                        .iter()
                        .map(|(k, v)| (k.clone(), decode(v)))
                        .collect();
                    let fields_set = items[2]
                        .as_list()
                        .expect("the fields set")
                        .iter()
                        .map(|f| f.as_str().expect("a name").to_owned())
                        .collect();
                    let extra = match &items[3] {
                        Golden::Null => None,
                        Golden::Map(map) => {
                            Some(map.iter().map(|(k, v)| (k.clone(), decode(v))).collect())
                        }
                        other => panic!("extra {other:?}"),
                    };
                    Value::Model(Box::new(ModelInstance {
                        class: Arc::clone(class),
                        dict,
                        fields_set,
                        extra,
                        private: None,
                    }))
                }
                other => panic!("unknown tag {other}"),
            }
        }
        other => panic!("no pydantic value for {other:?}"),
    }
}

const RESERVED_KEYS: [&str; 5] = ["$f64", "$np", "$nd", "$bytes", "$shared"];

fn tagged(tag: &str, items: impl IntoIterator<Item = Golden>) -> Golden {
    let mut list = vec![Golden::Str(tag.to_owned())];
    list.extend(items);
    Golden::List(list)
}

fn str_map(pairs: &[(String, Value)]) -> Golden {
    let mut map = Map::new();
    for (key, value) in pairs {
        map.insert(key.clone(), encode(value));
    }
    Golden::Map(map)
}

/// Returns a value in its golden form.
pub fn encode(value: &Value) -> Golden {
    match value {
        Value::None => Golden::Null,
        Value::Bool(b) => Golden::Bool(*b),
        Value::Int(Int::Small(int)) => Golden::Int(*int),
        Value::Int(int) => tagged("int", [Golden::Str(int.to_string())]),
        Value::Float(float) => Golden::Float(*float),
        Value::Str(text) => Golden::Str(text.clone()),
        Value::Bytes(bytes) => Golden::Bytes(bytes.clone()),
        Value::List(items) => tagged("list", items.iter().map(encode)),
        Value::Tuple(items) => tagged("tuple", items.iter().map(encode)),
        Value::Set(items) => tagged("set", items.iter().map(encode)),
        Value::FrozenSet(items) => tagged("frozenset", items.iter().map(encode)),
        Value::Dict(dict) => {
            if dict
                .iter()
                .all(|(k, _)| matches!(k, Value::Str(s) if !RESERVED_KEYS.contains(&s.as_str())))
            {
                let mut map = Map::new();
                for (key, item) in dict.iter() {
                    if let Value::Str(key) = key {
                        map.insert(key.clone(), encode(item));
                    }
                }
                Golden::Map(map)
            } else {
                tagged(
                    "dict",
                    dict.iter()
                        .map(|(k, v)| Golden::List(vec![encode(k), encode(v)])),
                )
            }
        }
        Value::Enum(member) => tagged(
            "enum",
            [
                Golden::Str(member.class.name.clone()),
                Golden::Str(member.name().to_owned()),
            ],
        ),
        Value::Model(model) => tagged(
            "model",
            [
                Golden::Str(model.class.name.clone()),
                str_map(&model.dict),
                Golden::List(
                    model
                        .fields_set_sorted()
                        .into_iter()
                        .map(Golden::Str)
                        .collect(),
                ),
                model
                    .extra
                    .as_ref()
                    .map_or(Golden::Null, |extra| str_map(extra)),
            ],
        ),
        Value::Exception(error) => tagged(
            "exception",
            [
                Golden::Str(error.class.clone()),
                Golden::Str(error.message.clone()),
            ],
        ),
        Value::Ext(ext) => {
            if let Some(path) = ext.0.as_any().downcast_ref::<PathObject>() {
                tagged(
                    "path",
                    [
                        Golden::Str(ext.0.type_name().to_owned()),
                        Golden::Str(path.text.clone()),
                    ],
                )
            } else {
                panic!("no golden form for an object of {}", ext.0.class_repr())
            }
        }
    }
}

// --------------------------------------------------------------------------------------
// Outcomes
// --------------------------------------------------------------------------------------

/// `error_outcome`: what a caller sees of a `ValidationError`.
pub fn error_outcome(error: &ValidationError) -> Golden {
    Golden::map([
        ("title", Golden::Str(error.title.clone())),
        (
            "count",
            Golden::Int(i64::try_from(error.error_count()).expect("few errors")),
        ),
        ("errors", encode(&error.errors())),
        ("str", Golden::Str(error.to_string())),
        ("json", attempt(error.json().map(Golden::Str))),
    ])
}

/// `attempt`: `{"ok": value}` or `{"raised": [class, message]}`.
pub fn attempt<E: eos_numeric::PyException>(result: Result<Golden, E>) -> Golden {
    match result {
        Ok(value) => Golden::map([("ok", value)]),
        Err(error) => Golden::map([(
            "raised",
            Golden::List(vec![
                Golden::Str(error.class_name().to_owned()),
                Golden::Str(error.to_string()),
            ]),
        )]),
    }
}

/// `attempt` of a function that raises a Python exception of any class.
pub fn attempt_py(result: Result<Golden, PyErrorValue>) -> Golden {
    match result {
        Ok(value) => Golden::map([("ok", value)]),
        Err(error) => Golden::map([(
            "raised",
            Golden::List(vec![Golden::Str(error.class), Golden::Str(error.message)]),
        )]),
    }
}

/// `instance_outcome(instance, private=False)`: the repr, fields set, value and the three
/// dumps of pydantic's `BaseModel`, each observed on its own.
pub fn instance_outcome(instance: &Value) -> Golden {
    let Value::Model(model) = instance else {
        panic!("not a model: {}", instance.repr());
    };
    let options = DumpOptions::default();
    Golden::map([
        ("repr", attempt_py(instance.try_repr().map(Golden::Str))),
        (
            "fields_set",
            Golden::List(
                model
                    .fields_set_sorted()
                    .into_iter()
                    .map(Golden::Str)
                    .collect(),
            ),
        ),
        ("value", encode(instance)),
        (
            "dump",
            attempt(serialize::model_dump(instance, &options).map(|v| encode(&v))),
        ),
        (
            "dump_json_mode",
            attempt(serialize::model_dump_json_mode(instance, &options).map(|v| encode(&v))),
        ),
        (
            "dump_json",
            attempt(serialize::model_dump_json(instance, &options, None).map(Golden::Str)),
        ),
    ])
}

// --------------------------------------------------------------------------------------
// The runtime of a recorded call
// --------------------------------------------------------------------------------------

/// What a call did outside the model, in the order the target records it.
#[derive(Default)]
pub struct Observed {
    pub logs: Mutex<Vec<Golden>>,
    pub lookups: Mutex<Vec<Golden>>,
    pub users: Mutex<Vec<Golden>>,
    pub ignored: Mutex<Vec<Golden>>,
}

impl Observed {
    /// Adds the observations that are not empty to an outcome, as `_with_observed` does.
    pub fn add_to(&self, pairs: &mut Vec<(&'static str, Golden)>) {
        for (key, items) in [
            ("logs", &self.logs),
            ("lookups", &self.lookups),
            ("users", &self.users),
            ("ignored", &self.ignored),
        ] {
            let items = items.lock().unwrap_or_else(PoisonError::into_inner);
            if !items.is_empty() {
                pairs.push((key, Golden::List(items.clone())));
            }
        }
    }
}

struct RecordingLog(Arc<Observed>);

impl LogSink for RecordingLog {
    fn log(&self, level: &str, message: &str) {
        self.0
            .logs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Golden::List(vec![
                Golden::Str(level.to_owned()),
                Golden::Str(message.to_owned()),
            ]));
    }
}

/// The stand-in of `SettingsBaseModel.config`: `general.data_output_path`.
struct StubConfig(Value);

impl SettingsConfig for StubConfig {
    fn data_output_path(&self) -> Result<Value, PyErrorValue> {
        Ok(self.0.clone())
    }
}

/// The runtime of the recorded `context` of a call and what it observes.
pub fn runtime_of(context: Option<&Golden>) -> (Runtime, Arc<Observed>) {
    let observed = Arc::new(Observed::default());
    let mut variables = Vec::new();
    let mut config: Option<Arc<dyn SettingsConfig>> = None;
    if let Some(Golden::Map(context)) = context {
        if let Some(env) = context.get("env") {
            for (name, value) in env.as_map().expect("variables") {
                variables.push((
                    name.clone(),
                    OsString::from(value.as_str().expect("a value")),
                ));
            }
        }
        if let Some(stub) = context.get("config") {
            let path = match stub.as_map().expect("a config").get("data_output_path") {
                Some(Golden::Str(text)) => PathObject::new(text, true).value(),
                _ => Value::None,
            };
            config = Some(Arc::new(StubConfig(path)));
        }
    }
    // The machine of the recording has no `/.dockerenv`; a call may answer it.
    let docker = matches!(
        context,
        Some(Golden::Map(context)) if matches!(context.get("docker"), Some(Golden::Bool(true)))
    );
    let mut documentation_mode = false;
    let mut ems: Option<Arc<dyn EnergyManagement>> = None;
    if let Some(Golden::Map(context)) = context {
        documentation_mode = matches!(context.get("documentation"), Some(Golden::Bool(true)));
        if let Some(Golden::Map(spec)) = context.get("ems") {
            ems = Some(Arc::new(if let Some(message) = spec.get("raises") {
                StubEms::Raises(message.as_str().expect("a message").to_owned())
            } else if let Some(columns) = spec.get("columns") {
                StubEms::Columns(
                    columns
                        .as_list()
                        .expect("columns")
                        .iter()
                        .map(|column| column.as_str().expect("a column").to_owned())
                        .collect(),
                )
            } else {
                StubEms::NoSolution
            }));
        }
    }
    let runtime = Runtime {
        environment: Arc::new(FixedEnvironment(variables)),
        config,
        documentation_mode,
        ems,
        hosts: Arc::new(StubHosts(Arc::clone(&observed))),
        users: Arc::new(StubUsers(Arc::clone(&observed))),
        log: Arc::new(RecordingLog(Arc::clone(&observed))),
        files: Arc::new(StubFiles { docker }),
    };
    (runtime, observed)
}

/// The answers of the stand-in of `socket.gethostbyname`, by name (`HOSTS` of the target).
const HOSTS: [(&str, &str); 3] = [
    ("localhost", "127.0.0.1"),
    ("eos.local", "192.168.1.5"),
    ("EOS.LOCAL.", "192.168.1.5"),
];

/// The users of the stand-in of `pwd.getpwnam` (`USERS` of the target).
const USERS: [&str; 2] = ["root", "eos"];

/// The answer `["raised", class, message]` of an observation.
fn raised_answer(error: &PyErrorValue) -> Golden {
    Golden::List(vec![
        Golden::Str("raised".to_owned()),
        Golden::Str(error.class.clone()),
        Golden::Str(error.message.clone()),
    ])
}

/// The stand-in of `socket.gethostbyname` of the target: non-ASCII names are unknown, ASCII
/// names pass the codec idna and are looked up in `HOSTS`.
struct StubHosts(Arc<Observed>);

impl HostLookup for StubHosts {
    fn gethostbyname(&self, name: &str) -> Result<String, PyErrorValue> {
        let unknown = PyErrorValue {
            class: "gaierror".to_owned(),
            message: "[Errno -2] Name or service not known".to_owned(),
        };
        let result = if name.is_ascii() {
            runtime::idna_encode_ascii(name).and_then(|()| {
                HOSTS
                    .iter()
                    .find(|(known, _)| *known == name)
                    .map(|(_, address)| (*address).to_owned())
                    .ok_or(unknown)
            })
        } else {
            Err(unknown)
        };
        let answer = match &result {
            Ok(address) => Golden::Str(address.clone()),
            Err(error) => raised_answer(error),
        };
        self.0
            .lookups
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Golden::List(vec![Golden::Str(name.to_owned()), answer]));
        result
    }
}

/// The stand-in of `pwd.getpwnam` of the target.
struct StubUsers(Arc<Observed>);

impl UserDatabase for StubUsers {
    fn getpwnam(&self, name: &str) -> Result<(), PyErrorValue> {
        let result = if name.contains('\0') {
            Err(PyErrorValue {
                class: "ValueError".to_owned(),
                message: "embedded null byte".to_owned(),
            })
        } else if USERS.contains(&name) {
            Ok(())
        } else {
            let message = format!(
                "getpwnam(): name not found: {}",
                eos_time::pystr::repr(name)
            );
            Err(PyErrorValue {
                class: "KeyError".to_owned(),
                message: eos_time::pystr::repr(&message),
            })
        };
        let answer = match &result {
            Ok(()) => Golden::Bool(true),
            Err(error) => raised_answer(error),
        };
        self.0
            .users
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Golden::List(vec![Golden::Str(name.to_owned()), answer]));
        result
    }
}

/// The answers of `os.path.exists`: `/.dockerenv` as the call gives it, no other file.
struct StubFiles {
    docker: bool,
}

impl FileSystem for StubFiles {
    fn exists(&self, path: &str) -> bool {
        self.docker && path == "/.dockerenv"
    }
}

/// The stand-in of `get_ems()` of `_get_ems` of the target.
enum StubEms {
    NoSolution,
    Columns(Vec<String>),
    Raises(String),
}

impl EnergyManagement for StubEms {
    fn optimization_solution_columns(&self) -> Result<Option<Vec<String>>, PyErrorValue> {
        match self {
            Self::NoSolution => Ok(None),
            Self::Columns(columns) => Ok(Some(columns.clone())),
            Self::Raises(message) => Err(PyErrorValue {
                class: "RuntimeError".to_owned(),
                message: message.clone(),
            }),
        }
    }
}

/// The paths of `ignored` of a context: `_ignored_search_settings` at the start of a call.
fn preset_ignored(context: Option<&Golden>) -> Vec<String> {
    match context {
        Some(Golden::Map(context)) => context
            .get("ignored")
            .and_then(|paths| paths.as_list().ok())
            .map(|paths| {
                paths
                    .iter()
                    .map(|path| path.as_str().expect("a path").to_owned())
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// The optional argument `context` of a call.
pub fn context(call: &Call) -> Option<&Golden> {
    call.args()
        .get("context")
        .filter(|value| !matches!(value, Golden::Null))
}

/// Runs `f` in the runtime of the call's context and returns its result and observations.
pub fn in_context<T>(call: &Call, f: impl FnOnce() -> T) -> (T, Arc<Observed>) {
    let (runtime, observed) = runtime_of(context(call));
    let ignored = preset_ignored(context(call));
    let result = runtime::scoped(runtime, || {
        optimization::set_ignored_search_settings(ignored);
        optimization::clear_unknown_penalties();
        let result = f();
        *observed
            .ignored
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = optimization::ignored_search_settings()
            .into_iter()
            .map(Golden::Str)
            .collect();
        optimization::set_ignored_search_settings(Vec::new());
        result
    });
    (result, observed)
}

pub fn str_arg<'a>(call: &'a Call, name: &str) -> Result<&'a str, Error> {
    call.arg(name)?.as_str()
}

// --------------------------------------------------------------------------------------
// Replays
// --------------------------------------------------------------------------------------

/// The entry `raised` of an outcome: the class and message of an exception that is not a
/// `ValidationError`.
pub fn raised_entry(error: &PyErrorValue) -> Golden {
    Golden::List(vec![
        Golden::Str(error.class.clone()),
        Golden::Str(error.message.clone()),
    ])
}

/// The exception a validator function raises when Python calls it directly.
pub fn fn_error_raised(error: FnError) -> PyErrorValue {
    match error {
        FnError::Value(message) => PyErrorValue {
            class: "ValueError".to_owned(),
            message,
        },
        FnError::Other(error) => error,
        // A `ValueError` raised inside the validator, converted to a `value_error`.
        FnError::Known(kind) if kind.type_name == "value_error" => {
            match kind.ctx.iter().find(|(key, _)| key == "error") {
                Some((_, Value::Exception(error))) => error.clone(),
                _ => panic!("a value_error without its exception"),
            }
        }
        other => panic!("a validator of this crate raised {other:?}"),
    }
}

/// Loads a case and ticks all its calls off without comparing them, for a case that waits
/// for another crate; the replay that runs next in the test reports it.
///
/// # Errors
///
/// A case that does not load.
pub fn skip_case(name: &str, reason: &str) -> Result<(), Error> {
    for call in &Case::load(name)?.calls {
        call.skip(reason);
    }
    Ok(())
}

/// Replays a case of `validate(model, data, kind, context)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_validate(name: &str) -> Result<(), Error> {
    let registry = registry();
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let data = call.arg("data")?;
        let kind = str_arg(call, "kind")?;
        let (outcome, observed) = in_context(call, || {
            let result = if kind == "python" {
                model::model_validate(class, &decode(data), None)
            } else {
                model::model_validate_json(class, data.as_str().expect("a text"), None)
            };
            match result {
                Ok(instance) => ("ok", instance_outcome(&instance)),
                Err(ModelError::Validation(error)) => ("error", error_outcome(&error)),
                Err(ModelError::Raised(error)) => ("raised", raised_entry(&error)),
            }
        });
        let mut pairs = vec![outcome];
        observed.add_to(&mut pairs);
        report.add(call.compare_result(Golden::map(pairs)));
    }
    report.finish();
    Ok(())
}

/// Replays a case of `assign(model, data, field, value, context)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_assign(name: &str) -> Result<(), Error> {
    let registry = registry();
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let field = str_arg(call, "field")?;
        let (outcome, observed) = in_context(call, || {
            let mut instance =
                model::model_validate(class, &decode(call.arg("data").expect("data")), None)
                    .expect("valid data");
            let result = model::setattr(
                &mut instance,
                field,
                decode(call.arg("value").expect("value")),
            );
            let state = instance_outcome(&instance);
            let outcome = match result {
                Ok(()) => ("ok", Golden::Bool(true)),
                Err(ModelError::Validation(error)) => ("error", error_outcome(&error)),
                Err(ModelError::Raised(error)) => ("raised", raised_entry(&error)),
            };
            vec![outcome, ("state", state)]
        });
        let mut pairs = outcome;
        observed.add_to(&mut pairs);
        report.add(call.compare_result(Golden::map(pairs)));
    }
    report.finish();
    Ok(())
}

/// The keywords of a recorded `dump`: the arguments of the overridden `model_dump` and the
/// indent of `model_dump_json`.
fn dump_args(options: &Golden) -> (DumpArgs, Option<Indent>) {
    let mut args = DumpArgs::default();
    let mut indent = None;
    for (key, value) in options.as_map().expect("options") {
        let flag = || value.as_bool().expect("a bool");
        match key.as_str() {
            "mode" => args.json_mode = value.as_str().expect("a mode") == "json",
            "indent" => indent = Some(Indent::Width(value.as_i64().expect("an indent"))),
            "include" => args.options.include = Some(decode(value)),
            "exclude" => args.options.exclude = Some(decode(value)),
            "by_alias" => args.options.by_alias = flag(),
            "exclude_unset" => args.options.exclude_unset = flag(),
            "exclude_defaults" => args.options.exclude_defaults = flag(),
            "exclude_none" => args.options.exclude_none = flag(),
            "include_computed_fields" => args.include_computed_fields = flag(),
            "exclude_computed_fields" => args.exclude_computed_fields = Some(flag()),
            other => panic!("unknown option {other}"),
        }
    }
    (args, indent)
}

/// Replays a case of `dump(model, data, options, context)`.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_dump(name: &str) -> Result<(), Error> {
    let registry = registry();
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        let (mut args, indent) = dump_args(call.arg("options")?);
        let (outcome, observed) = in_context(call, || {
            let instance =
                model::model_validate(class, &decode(call.arg("data").expect("data")), None)
                    .expect("valid data");
            let python = attempt(model_dump(&instance, &args).map(|v| encode(&v)));
            args.json_mode = false;
            let json = attempt(model_dump_json(&instance, &args, indent.clone()).map(Golden::Str));
            vec![("python", python), ("json", json)]
        });
        let mut pairs = outcome;
        observed.add_to(&mut pairs);
        report.add(call.compare_result(Golden::map(pairs)));
    }
    report.finish();
    Ok(())
}

/// Replays `describe(model)`: the declaration against `model_fields` and the rest.
///
/// # Errors
///
/// A case that does not load.
pub fn replay_describe(name: &str) -> Result<(), Error> {
    let registry = registry();
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let class = registry.model(str_arg(call, "model")?);
        // The factories read the environment: evaluated in the runtime of the recorder.
        let description = runtime::scoped(plain_runtime(), || describe::description(class));
        report.add(call.compare_result(description));
    }
    report.finish();
    Ok(())
}
