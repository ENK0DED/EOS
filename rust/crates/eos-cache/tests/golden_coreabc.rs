//! Replays the golden cases of `akkudoktoreos.core.coreabc`
//! (`parity/targets/corecoreabc.py`).
//!
//! Each call is a script of operations on a fresh process ([`Registry`]); the classes of
//! the target are written here on the registry the way a crate writes its singletons,
//! and the stand-ins of the accessor classes are registered as their crates will do.

use std::cell::RefCell;
use std::collections::HashMap;
use std::marker::PhantomData;
use std::sync::{Arc, Mutex};

use eos_cache::coreabc::{
    self, AdapterMixin, ConfigInit, ConfigMixin, DatabaseMixin, EnergyManagementSystemMixin,
    Global, Handle, Instance, MeasurementMixin, PredictionMixin, Registry, Singleton, StartMixin,
    object_init,
};
use eos_parity::{Case, Error, Map, Report, Value};
use eos_time::datetime::{DateTime, DtClass};
use eos_time::error::{PyError, PyResult};
use eos_time::tz::{self, TzArg};

thread_local! {
    /// `TRACE` of the target.
    static TRACE: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
    /// `PLANS` of the target, by class name.
    static PLANS: RefCell<HashMap<&'static str, Vec<Value>>> = RefCell::new(HashMap::new());
    /// The objects of the script by address, in the order of their first appearance.
    static NUMBERS: RefCell<Vec<Handle>> = const { RefCell::new(Vec::new()) };
    /// `Failing.fail`.
    static FAIL: RefCell<bool> = const { RefCell::new(true) };
}

fn trace(line: Value) {
    TRACE.with(|t| t.borrow_mut().push(line));
}

fn number(handle: &Handle) -> i64 {
    NUMBERS.with(|numbers| {
        let mut numbers = numbers.borrow_mut();
        let address = Arc::as_ptr(handle).cast::<()>();
        if let Some(found) = numbers
            .iter()
            .position(|h| Arc::as_ptr(h).cast::<()>() == address)
        {
            return i64::try_from(found).unwrap_or(i64::MAX);
        }
        numbers.push(handle.clone());
        i64::try_from(numbers.len() - 1).unwrap_or(i64::MAX)
    })
}

fn error_value(e: &PyError) -> Value {
    Value::list([Value::from(e.kind.name()), Value::from(e.message.as_str())])
}

// ---------------------------------------------------------------- the classes of SingletonMixin

#[derive(Default)]
struct Attributes {
    args: Option<Vec<Value>>,
    store: Option<Vec<Value>>,
    body_runs: Option<i64>,
}

trait Attributed {
    fn attributes(&self) -> &Mutex<Attributes>;
}

fn attributes_of<T: Attributed>(instance: &Instance<T>) -> Value {
    let mut entries: Vec<(String, Value)> = Vec::new();
    if instance.is_initialized() {
        entries.push(("_initialized".to_owned(), Value::Bool(true)));
    }
    let attrs = instance
        .attributes()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(args) = &attrs.args {
        entries.push(("args".to_owned(), Value::List(args.clone())));
    }
    if let Some(runs) = attrs.body_runs {
        entries.push(("body_runs".to_owned(), Value::Int(runs)));
    }
    if let Some(store) = &attrs.store {
        entries.push(("store".to_owned(), Value::List(store.clone())));
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Value::map(entries)
}

macro_rules! singleton_class {
    ($name:ident) => {
        #[derive(Default)]
        struct $name(Mutex<Attributes>);
        impl Singleton for $name {
            fn class_name() -> &'static str {
                stringify!($name)
            }
            fn blank() -> Self {
                Self::default()
            }
        }
        impl Attributed for $name {
            fn attributes(&self) -> &Mutex<Attributes> {
                &self.0
            }
        }
    };
}

singleton_class!(Plain);
singleton_class!(Guarded);
singleton_class!(SubGuarded);
singleton_class!(Unguarded);
singleton_class!(Storing);
singleton_class!(Failing);

fn with_attrs<T: Attributed>(instance: &Instance<T>, f: impl FnOnce(&mut Attributes)) {
    f(&mut instance
        .attributes()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner));
}

/// `Plain(*args)`: `SingletonMixin.__init__`, then `object.__init__(*args)`.
fn new_plain(r: &Registry, args: &[Value]) -> PyResult<Arc<Instance<Plain>>> {
    let instance = r.singleton_new::<Plain>();
    instance.mixin_init(|_| object_init(!args.is_empty()))?;
    Ok(instance)
}

/// `Guarded.__init__` and `SubGuarded.__init__` (inherited).
fn new_guarded<T: Singleton + Attributed>(
    r: &Registry,
    args: &[Value],
) -> PyResult<Arc<Instance<T>>> {
    let instance = r.singleton_new::<T>();
    trace(Value::list([
        Value::from(format!("{}.__init__", T::class_name())),
        Value::List(args.to_vec()),
    ]));
    if instance.is_initialized() {
        return Ok(instance);
    }
    with_attrs(&instance, |a| a.args = Some(args.to_vec()));
    instance.mixin_init(|_| object_init(false))?;
    Ok(instance)
}

fn new_unguarded(r: &Registry) -> PyResult<Arc<Instance<Unguarded>>> {
    let instance = r.singleton_new::<Unguarded>();
    trace(Value::list(["Unguarded.__init__"]));
    instance.mixin_init(|_| object_init(false))?;
    with_attrs(&instance, |a| {
        a.body_runs = Some(a.body_runs.unwrap_or(0) + 1)
    });
    Ok(instance)
}

fn new_storing(r: &Registry, args: &[Value]) -> PyResult<Arc<Instance<Storing>>> {
    let instance = r.singleton_new::<Storing>();
    trace(Value::list([
        Value::from("Storing.__init__"),
        Value::List(args.to_vec()),
    ]));
    if instance.is_initialized() {
        return Ok(instance);
    }
    with_attrs(&instance, |a| a.store = Some(args.to_vec()));
    instance.mixin_init(|_| object_init(!args.is_empty()))?;
    Ok(instance)
}

fn new_failing(r: &Registry) -> PyResult<Arc<Instance<Failing>>> {
    let instance = r.singleton_new::<Failing>();
    trace(Value::list(["Failing.__init__"]));
    if instance.is_initialized() {
        return Ok(instance);
    }
    if FAIL.with(|f| *f.borrow()) {
        return Err(PyError::value("Failing.__init__ failed"));
    }
    instance.mixin_init(|_| object_init(false))?;
    Ok(instance)
}

fn new_object(r: &Registry, class: &str, args: &[Value]) -> Result<PyResult<Value>, Error> {
    fn shown<T: Attributed + Singleton>(instance: PyResult<Arc<Instance<T>>>) -> PyResult<Value> {
        let instance = instance?;
        let attributes = attributes_of(&instance);
        let handle: Handle = instance;
        Ok(Value::map([
            ("object", Value::Int(number(&handle))),
            ("attributes", attributes),
        ]))
    }
    Ok(match class {
        "Plain" => shown(new_plain(r, args)),
        "Guarded" => shown(new_guarded::<Guarded>(r, args)),
        "SubGuarded" => shown(new_guarded::<SubGuarded>(r, args)),
        "Unguarded" => shown(new_unguarded(r)),
        "Storing" => shown(new_storing(r, args)),
        "Failing" => shown(new_failing(r)),
        other => return Err(Error::Value(format!("unknown class {other}"))),
    })
}

fn attributes_op(r: &Registry, class: &str) -> Result<Value, Error> {
    fn of<T: Attributed + Singleton>(r: &Registry) -> Value {
        attributes_of(&r.singleton_new::<T>())
    }
    Ok(match class {
        "Plain" => of::<Plain>(r),
        "Guarded" => of::<Guarded>(r),
        "SubGuarded" => of::<SubGuarded>(r),
        "Unguarded" => of::<Unguarded>(r),
        "Storing" => of::<Storing>(r),
        "Failing" => of::<Failing>(r),
        other => return Err(Error::Value(format!("unknown class {other}"))),
    })
}

fn class_op(r: &Registry, kind: &str, class: &str) -> Result<Value, Error> {
    fn op<T: Singleton>(r: &Registry, kind: &str) -> Value {
        if kind == "has" {
            Value::Bool(r.has_instance::<T>())
        } else {
            r.reset_instance::<T>();
            Value::Null
        }
    }
    Ok(match class {
        "Plain" => op::<Plain>(r, kind),
        "Guarded" => op::<Guarded>(r, kind),
        "SubGuarded" => op::<SubGuarded>(r, kind),
        "Unguarded" => op::<Unguarded>(r, kind),
        "Storing" => op::<Storing>(r, kind),
        "Failing" => op::<Failing>(r, kind),
        other => return Err(Error::Value(format!("unknown class {other}"))),
    })
}

// ---------------------------------------------------------------- the accessor stand-ins

trait Kind: Send + Sync + 'static {
    const NAME: &'static str;
}

macro_rules! stand_in_kind {
    ($kind:ident, $name:literal) => {
        struct $kind;
        impl Kind for $kind {
            const NAME: &'static str = $name;
        }
    };
}

stand_in_kind!(AdapterKind, "StandInAdapter");
stand_in_kind!(ConfigKind, "StandInConfig");
stand_in_kind!(DatabaseKind, "StandInDatabase");
stand_in_kind!(EmsKind, "StandInEms");
stand_in_kind!(MeasurementKind, "StandInMeasurement");
stand_in_kind!(PredictionKind, "StandInPrediction");
stand_in_kind!(ResourceRegistryKind, "StandInResourceRegistry");

struct StandIn<K: Kind>(PhantomData<K>);

impl<K: Kind> Singleton for StandIn<K> {
    fn class_name() -> &'static str {
        K::NAME
    }
    fn blank() -> Self {
        Self(PhantomData)
    }
}

fn global_of(name: &str) -> Result<Global, Error> {
    Ok(match name {
        "adapter" => Global::Adapter,
        "config" => Global::Config,
        "database" => Global::Database,
        "ems" => Global::Ems,
        "measurement" => Global::Measurement,
        "prediction" => Global::Prediction,
        "resource_registry" => Global::ResourceRegistry,
        other => return Err(Error::Value(format!("unknown accessor {other}"))),
    })
}

fn init_of(value: &Value) -> Result<ConfigInit, Error> {
    match value {
        Value::Bool(b) => Ok(ConfigInit::Bool(*b)),
        Value::Map(entries) => Ok(ConfigInit::Dict(
            entries
                .iter()
                .map(|(k, v)| Ok((k.clone(), v.as_bool()?)))
                .collect::<Result<_, Error>>()?,
        )),
        other => Err(Error::Value(format!("init {}", other.describe()))),
    }
}

fn accessor(r: &Registry, global: Global, init: &ConfigInit) -> PyResult<Handle> {
    match (global, init) {
        (Global::Config, init) => r.get_config(init),
        (other, ConfigInit::Bool(b)) => r.get(other, *b),
        (other, ConfigInit::Dict(_)) => r.get(other, init.truthy()),
    }
}

fn init_config_value(r: &Registry) -> Value {
    Value::map(
        r.init_config_eos()
            .into_iter()
            .map(|(k, v)| (k, Value::Bool(v))),
    )
}

/// `_StandIn.__init__`: trace, the guard, the plan, `SingletonMixin.__init__`.
fn construct_stand_in<K: Kind>(r: &Registry) -> PyResult<Handle> {
    let instance = r.singleton_new::<StandIn<K>>();
    trace(Value::list([
        Value::from(format!("{}.__init__", K::NAME)),
        Value::Bool(instance.is_initialized()),
    ]));
    if !instance.is_initialized() {
        let plan = PLANS.with(|p| p.borrow().get(K::NAME).cloned().unwrap_or_default());
        for action in &plan {
            run_action::<K>(r, &instance, action)?;
        }
        instance.mixin_init(|_| object_init(false))?;
    }
    Ok(instance)
}

fn run_action<K: Kind>(
    r: &Registry,
    instance: &Instance<StandIn<K>>,
    action: &Value,
) -> PyResult<()> {
    let parts = action
        .as_list()
        .map_err(|e| PyError::value(e.to_string()))?;
    let kind = parts
        .first()
        .and_then(|k| k.as_str().ok())
        .unwrap_or_default();
    match kind {
        "get" => {
            let (Some(name), Some(init)) = (parts.get(1), parts.get(2)) else {
                return Err(PyError::value("bad action"));
            };
            let name = name.as_str().map_err(|e| PyError::value(e.to_string()))?;
            let global = global_of(name).map_err(|e| PyError::value(e.to_string()))?;
            let init = init_of(init).map_err(|e| PyError::value(e.to_string()))?;
            let outcome = match accessor(r, global, &init) {
                Ok(handle) => Value::list([Value::from("object"), Value::Int(number(&handle))]),
                Err(e) => error_value(&e),
            };
            trace(Value::list([
                Value::from(K::NAME),
                Value::from("get"),
                Value::from(name),
                outcome,
            ]));
        }
        "mark" => instance.mark_initialized(),
        "raise" => return Err(PyError::value(format!("{} failed", K::NAME))),
        "singletons_init" => {
            r.singletons_init()?;
            trace(Value::list([K::NAME, "singletons_init"]));
        }
        "init_config_eos" => trace(Value::list([
            Value::from(K::NAME),
            Value::from("init_config_eos"),
            init_config_value(r),
        ])),
        other => return Err(PyError::value(format!("unknown action {other}"))),
    }
    Ok(())
}

fn factory<K: Kind>() -> coreabc::Factory {
    Arc::new(|r: &Registry| construct_stand_in::<K>(r))
}

/// A fresh process with the stand-ins registered.
fn fresh_registry() -> Arc<Registry> {
    let r = Arc::new(Registry::new());
    r.register(Global::Adapter, factory::<AdapterKind>());
    r.register_config::<StandIn<ConfigKind>>(factory::<ConfigKind>());
    r.register(Global::Database, factory::<DatabaseKind>());
    r.register(Global::Ems, factory::<EmsKind>());
    r.register(Global::Measurement, factory::<MeasurementKind>());
    r.register(Global::Prediction, factory::<PredictionKind>());
    r.register(Global::ResourceRegistry, factory::<ResourceRegistryKind>());
    r.register_ems_start(Arc::new(|_ems: &Handle| {
        DateTime::create(
            2024,
            6,
            15,
            10,
            20,
            30,
            123_456,
            Some(&TzArg::Tz(tz::utc())),
            0,
            false,
            DtClass::Pendulum,
        )
    }));
    TRACE.with(|t| t.borrow_mut().clear());
    PLANS.with(|p| p.borrow_mut().clear());
    NUMBERS.with(|n| n.borrow_mut().clear());
    FAIL.with(|f| *f.borrow_mut() = true);
    r
}

struct Started;
impl EnergyManagementSystemMixin for Started {}
impl StartMixin for Started {}
struct Mixed;
impl ConfigMixin for Mixed {}
impl AdapterMixin for Mixed {}
impl MeasurementMixin for Mixed {}
impl PredictionMixin for Mixed {}
impl EnergyManagementSystemMixin for Mixed {}
impl DatabaseMixin for Mixed {}

fn mixin(name: &str) -> PyResult<Handle> {
    fn erase<T: Send + Sync + 'static>(found: PyResult<Arc<T>>) -> PyResult<Handle> {
        found.map(|a| -> Handle { a })
    }
    match name {
        "config" => erase(<Mixed as ConfigMixin>::config::<
            Instance<StandIn<ConfigKind>>,
        >()),
        "adapter" => erase(<Mixed as AdapterMixin>::adapter::<
            Instance<StandIn<AdapterKind>>,
        >()),
        "measurement" => erase(<Mixed as MeasurementMixin>::measurement::<
            Instance<StandIn<MeasurementKind>>,
        >()),
        "prediction" => erase(<Mixed as PredictionMixin>::prediction::<
            Instance<StandIn<PredictionKind>>,
        >()),
        "ems" => erase(<Mixed as EnergyManagementSystemMixin>::ems::<
            Instance<StandIn<EmsKind>>,
        >()),
        _ => erase(<Mixed as DatabaseMixin>::database::<
            Instance<StandIn<DatabaseKind>>,
        >()),
    }
}

fn operation(r: &Registry, op: &[Value]) -> Result<PyResult<Value>, Error> {
    let kind = op
        .first()
        .ok_or(Error::Value("empty op".to_owned()))?
        .as_str()?;
    let arg = |i: usize| {
        op.get(i)
            .ok_or(Error::Value(format!("op {kind} needs {i}")))
    };
    Ok(match kind {
        "new" => return new_object(r, arg(1)?.as_str()?, arg(2)?.as_list()?),
        "attributes" => Ok(attributes_op(r, arg(1)?.as_str()?)?),
        "reset" | "has" => Ok(class_op(r, kind, arg(1)?.as_str()?)?),
        "fail" => {
            let on = arg(1)?.as_bool()?;
            FAIL.with(|f| *f.borrow_mut() = on);
            Ok(Value::Null)
        }
        "get" => {
            let global = global_of(arg(1)?.as_str()?)?;
            let init = init_of(arg(2)?)?;
            accessor(r, global, &init).map(|h| Value::map([("object", Value::Int(number(&h)))]))
        }
        "get_default" => {
            let global = global_of(arg(1)?.as_str()?)?;
            accessor(r, global, &ConfigInit::Bool(false))
                .map(|h| Value::map([("object", Value::Int(number(&h)))]))
        }
        "plan" => {
            let name = match global_of(arg(1)?.as_str()?)? {
                Global::Adapter => AdapterKind::NAME,
                Global::Config => ConfigKind::NAME,
                Global::Database => DatabaseKind::NAME,
                Global::Ems => EmsKind::NAME,
                Global::Measurement => MeasurementKind::NAME,
                Global::Prediction => PredictionKind::NAME,
                Global::ResourceRegistry => ResourceRegistryKind::NAME,
            };
            let plan = arg(2)?.as_list()?.to_vec();
            PLANS.with(|p| p.borrow_mut().insert(name, plan));
            Ok(Value::Null)
        }
        "documentation_mode" => {
            r.set_documentation_mode(arg(1)?.as_bool()?);
            Ok(Value::Bool(coreabc::documentation_mode()))
        }
        "config_initialized" => Ok(Value::Bool(coreabc::config_initialized())),
        "init_config_eos" => Ok(init_config_value(r)),
        "singletons_init" => coreabc::singletons_init().map(|()| Value::Null),
        "mixin" => {
            mixin(arg(1)?.as_str()?).map(|h| Value::map([("object", Value::Int(number(&h)))]))
        }
        "ems_start_datetime" => <Started as StartMixin>::ems_start_datetime()
            .and_then(|dt| dt.to_iso8601_string().map(Value::from)),
        other => return Err(Error::Value(format!("unknown op {other}"))),
    })
}

fn run_script(ops: &[Value]) -> Result<Value, Error> {
    let r = fresh_registry();
    coreabc::with_registry(r.clone(), || {
        let mut outcomes = Vec::new();
        for op in ops {
            TRACE.with(|t| t.borrow_mut().clear());
            let mut entries: Vec<(String, Value)> = Vec::new();
            let op = op.as_list()?;
            let (outcome, logs) = eos_log::capture(eos_log::Level::Trace, || operation(&r, op));
            match outcome? {
                Ok(value) => entries.push(("result".to_owned(), value)),
                Err(e) => entries.push(("raises".to_owned(), error_value(&e))),
            }
            entries.push((
                "trace".to_owned(),
                Value::List(TRACE.with(|t| t.borrow().clone())),
            ));
            let logs = logs
                .into_iter()
                .map(|record| Value::list([record.level.name(), record.message.as_str()]))
                .collect();
            entries.push(("logs".to_owned(), Value::List(logs)));
            outcomes.push(Value::Map(entries.into_iter().collect::<Map>()));
        }
        Ok(Value::List(outcomes))
    })
}

fn replay(case: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(case)?.calls {
        let outcomes = run_script(call.arg("ops")?.as_list()?)?;
        report.add(call.compare_result(outcomes));
    }
    report.finish();
    Ok(())
}

#[test]
fn singleton_script() -> Result<(), Error> {
    replay("core/coreabc/singleton/run_singleton_script")
}

#[test]
fn accessor_script() -> Result<(), Error> {
    replay("core/coreabc/accessors/run_accessor_script")
}

/// Threads that construct one class at once get one instance, and its `__init__` body
/// runs once behind the guard (`SingletonMixin._lock`).
#[test]
fn threads_share_one_instance() {
    let r = Arc::new(Registry::new());
    let handles: Vec<_> = (0..8)
        .map(|_| {
            let r = r.clone();
            std::thread::spawn(move || {
                let instance = r.singleton_new::<Plain>();
                Arc::as_ptr(&instance) as usize
            })
        })
        .collect();
    let addresses: Vec<usize> = handles
        .into_iter()
        .map(|h| h.join().unwrap_or_default())
        .collect();
    assert!(addresses.iter().all(|a| *a == addresses[0] && *a != 0));
}
