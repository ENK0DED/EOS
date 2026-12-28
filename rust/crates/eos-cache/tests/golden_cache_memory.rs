//! Replays the golden cases of the in-memory store of `akkudoktoreos.core.cache`
//! (`parity/targets/corecache.py`, `run_memory_script`).
//!
//! Each call is a script of operations on a fresh process ([`Registry`]) in which the
//! four functions of the target are decorated. A NaN of the target is an object with an
//! identity; the port's `Value::Float` has none, so the script's NaNs are identity
//! objects of type `float` here (see `float_nan_is_a_new_object_every_time`).

use std::cell::RefCell;
use std::sync::Arc;

use eos_cache::cache::{
    CacheEnergyManagementStore, CachedFunction, cache_energy_management, store_vars,
};
use eos_cache::cachebox::{PyObject, kwds_mark};
use eos_cache::coreabc::{Instance, Registry};
use eos_parity::{Case, Error, Map, Report, Value};
use eos_pydantic::value::{Dict, Int, Value as Py};
use eos_time::error::{PyError, PyResult};

thread_local! {
    /// `BODY` of the target: the lines the function bodies wrote.
    static BODY: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
}

/// The objects of one script: the holders, the NaNs, the store instances.
struct Script {
    registry: Arc<Registry>,
    functions: Vec<(&'static str, CachedFunction)>,
    holders: Vec<Py>,
    nans: Vec<Py>,
    stores: Vec<Arc<Instance<CacheEnergyManagementStore>>>,
}

fn bad(message: impl Into<String>) -> Error {
    Error::Value(message.into())
}

impl Script {
    fn new() -> Result<Self, Error> {
        let registry = Arc::new(Registry::new());
        let mut functions = Vec::new();
        for name in ["mem_echo", "mem_fail", "Holder.first", "Holder.second"] {
            let decorated = cache_energy_management(&registry, name)
                .map_err(|e| bad(format!("decorating {name}: {e:?}")))?;
            functions.push((name, decorated));
        }
        Ok(Self {
            registry,
            functions,
            holders: vec![
                PyObject::new_value("Holder", "0"),
                PyObject::new_value("Holder", "1"),
            ],
            nans: Vec::new(),
            stores: Vec::new(),
        })
    }

    fn decode(&mut self, value: &Value) -> Result<Py, Error> {
        Ok(match value {
            Value::Null => Py::None,
            Value::Bool(b) => Py::Bool(*b),
            Value::Int(i) => Py::Int(Int::Small(*i)),
            Value::Float(f) => Py::Float(*f),
            Value::Str(s) => Py::Str(s.clone()),
            Value::List(items) => Py::List(
                items
                    .iter()
                    .map(|item| self.decode(item))
                    .collect::<Result<_, _>>()?,
            ),
            Value::Map(map) => {
                if let Some(items) = map.get("tuple") {
                    Py::Tuple(
                        items
                            .as_list()?
                            .iter()
                            .map(|item| self.decode(item))
                            .collect::<Result<_, _>>()?,
                    )
                } else if let Some(n) = map.get("holder") {
                    self.holders[n.as_usize()?].clone()
                } else if map.get("nan").is_some() {
                    self.nans.push(PyObject::new_value("float", "nan"));
                    self.nans[self.nans.len() - 1].clone()
                } else if let Some(n) = map.get("same_nan") {
                    self.nans[n.as_usize()?].clone()
                } else {
                    let mut dict = Dict::new();
                    for (key, item) in map.iter() {
                        dict.insert(Py::Str(key.clone()), self.decode(item)?);
                    }
                    Py::Dict(dict)
                }
            }
            other => return Err(bad(format!("cannot decode {other:?}"))),
        })
    }

    fn encode(&self, value: &Py) -> Result<Value, Error> {
        Ok(match value {
            Py::None => Value::Null,
            Py::Bool(b) => Value::Bool(*b),
            Py::Int(Int::Small(i)) => Value::Int(*i),
            Py::Float(f) => Value::Float(*f),
            Py::Str(s) => Value::from(s.as_str()),
            Py::List(items) => Value::List(
                items
                    .iter()
                    .map(|item| self.encode(item))
                    .collect::<Result<_, _>>()?,
            ),
            Py::Tuple(items) => Value::map([(
                "tuple",
                Value::List(
                    items
                        .iter()
                        .map(|item| self.encode(item))
                        .collect::<Result<_, _>>()?,
                ),
            )]),
            Py::Dict(dict) => {
                let mut entries = Vec::new();
                for (key, item) in dict.iter() {
                    let Py::Str(key) = key else {
                        return Err(bad("dict key is no str"));
                    };
                    entries.push((key.clone(), self.encode(item)?));
                }
                Value::Map(entries.into_iter().collect::<Map>())
            }
            Py::Ext(_) => {
                let object = PyObject::of(value).ok_or_else(|| bad("unknown object"))?;
                let mark = kwds_mark();
                if PyObject::of(&mark).is_some_and(|m| m.id() == object.id()) {
                    Value::list(["kwds_mark"])
                } else if self.functions.iter().any(|(_, f)| {
                    PyObject::of(f.func()).is_some_and(|func| func.id() == object.id())
                }) {
                    Value::list(["function", object.label()])
                } else if let Some(n) = self
                    .holders
                    .iter()
                    .position(|h| PyObject::of(h).is_some_and(|h| h.id() == object.id()))
                {
                    Value::map([("holder", Value::Int(i64::try_from(n).unwrap_or(-1)))])
                } else if self
                    .nans
                    .iter()
                    .any(|n| PyObject::of(n).is_some_and(|n| n.id() == object.id()))
                {
                    Value::Float(f64::NAN)
                } else {
                    return Err(bad("unknown object"));
                }
            }
            other => return Err(bad(format!("cannot encode {other:?}"))),
        })
    }

    fn function(&self, name: &str) -> Result<&CachedFunction, Error> {
        self.functions
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, f)| f)
            .ok_or_else(|| bad(format!("unknown function {name}")))
    }

    fn call(
        &self,
        name: &str,
        args: &[Py],
        kwargs: &[(String, Py)],
    ) -> Result<PyResult<Py>, Error> {
        let function = self.function(name)?;
        let encoded = |value: &Py| self.encode(value).unwrap_or(Value::Null);
        Ok(function.call(&self.registry, args, kwargs, |args, kwargs| {
            let (x, rest, kwargs): (Option<Py>, &[Py], Vec<(String, Py)>) = {
                let skip = usize::from(name.starts_with("Holder."));
                let mut kwargs = kwargs.to_vec();
                if args.len() > skip {
                    (Some(args[skip].clone()), &args[skip + 1..], kwargs)
                } else {
                    let found = kwargs.iter().position(|(k, _)| k == "x");
                    let x = found.map(|i| kwargs.remove(i).1);
                    (x, &[], kwargs)
                }
            };
            let x = x.ok_or_else(|| PyError::type_error("missing x"))?;
            BODY.with(|b| {
                b.borrow_mut()
                    .push(Value::list([Value::from(name), encoded(&x)]))
            });
            match name {
                "mem_echo" => {
                    let mut dict = Dict::new();
                    for (k, v) in kwargs {
                        dict.insert(Py::Str(k), v);
                    }
                    Ok(Py::List(vec![
                        Py::Str("echo".to_owned()),
                        x,
                        Py::List(rest.to_vec()),
                        Py::Dict(dict),
                    ]))
                }
                "mem_fail" => match x {
                    Py::Int(Int::Small(i)) if i < 0 => {
                        Err(PyError::value(format!("negative: {i}")))
                    }
                    Py::Int(Int::Small(i)) => Ok(Py::Int(Int::Small(2 * i))),
                    _ => Err(PyError::type_error("not an int")),
                },
                "Holder.first" => Ok(Py::List(vec![Py::Str("first".to_owned()), x])),
                _ => Ok(Py::List(vec![Py::Str("second".to_owned()), x])),
            }
        }))
    }

    fn state(&self) -> Result<Value, Error> {
        let vars = store_vars(&self.registry);
        let state = vars.lock().clone();
        Ok(Value::map([
            (
                "len",
                Value::Int(i64::try_from(state.cache.len()).unwrap_or(-1)),
            ),
            ("hit_count", Value::Int(state.hit_count)),
            ("miss_count", Value::Int(state.miss_count)),
            (
                "last_event",
                state.last_event.map_or(Value::Null, Value::Int),
            ),
            ("last_key", self.encode(&state.last_key)?),
            ("last_value", self.encode(&state.last_value)?),
            ("generation", Value::Int(state.generation)),
        ]))
    }

    fn keys(&self) -> Result<Value, Error> {
        let vars = store_vars(&self.registry);
        let keys: Vec<Py> = vars.lock().cache.keys().cloned().collect();
        Ok(Value::List(
            keys.iter()
                .map(|k| self.encode(k))
                .collect::<Result<_, _>>()?,
        ))
    }

    fn operation(&mut self, op: &[Value]) -> Result<PyResult<Value>, Error> {
        let r = self.registry.clone();
        let shown = |s: &Self, result: PyResult<Py>| -> Result<PyResult<Value>, Error> {
            Ok(match result {
                Ok(value) => Ok(s.encode(&value)?),
                Err(e) => Err(e),
            })
        };
        Ok(match op[0].as_str()? {
            "call" => {
                let args: Vec<Py> = op[2]
                    .as_list()?
                    .iter()
                    .map(|a| self.decode(a))
                    .collect::<Result<_, _>>()?;
                let mut kwargs = Vec::new();
                for (k, v) in op[3].as_map()?.iter() {
                    kwargs.push((k.clone(), self.decode(v)?));
                }
                let result = self.call(op[1].as_str()?, &args, &kwargs)?;
                shown(self, result)?
            }
            "calls" => {
                let mut events = Vec::new();
                for x in op[2].as_list()? {
                    let x = self.decode(x)?;
                    if let Err(e) = self.call(op[1].as_str()?, &[x], &[])? {
                        return Ok(Err(e));
                    }
                    let last = store_vars(&r).lock().last_event;
                    events.push(last.map_or(Value::Null, Value::Int));
                }
                Ok(Value::List(events))
            }
            "getitem" => {
                let key = self.decode(&op[1])?;
                let result = CacheEnergyManagementStore::getitem(&r, &key);
                shown(self, result)?
            }
            "setitem" => {
                let key = self.decode(&op[1])?;
                let value = self.decode(&op[2])?;
                CacheEnergyManagementStore::setitem(&r, key, value).map(|()| Value::Null)
            }
            "locks" => Ok(Value::Int(
                i64::try_from(self.function(op[1].as_str()?)?.key_locks()).unwrap_or(-1),
            )),
            "len" => Ok(Value::Int(
                i64::try_from(CacheEnergyManagementStore::len(&r)).unwrap_or(-1),
            )),
            "clear" => {
                CacheEnergyManagementStore::clear(&r);
                Ok(Value::Null)
            }
            "repr" => CacheEnergyManagementStore::repr(&r).map(|s| Value::from(s.as_str())),
            "keys" => Ok(self.keys()?),
            "new_store" => match CacheEnergyManagementStore::new(&r) {
                Ok(instance) => {
                    let found = self.stores.iter().position(|s| Arc::ptr_eq(s, &instance));
                    let n = found.unwrap_or_else(|| {
                        self.stores.push(instance);
                        self.stores.len() - 1
                    });
                    Ok(Value::Int(i64::try_from(n).unwrap_or(-1)))
                }
                Err(e) => Err(e),
            },
            "reset_store" => {
                r.reset_instance::<CacheEnergyManagementStore>();
                Ok(Value::Null)
            }
            other => return Err(bad(format!("unknown operation {other}"))),
        })
    }
}

fn run_script(ops: &[Value]) -> Result<Value, Error> {
    let mut script = Script::new()?;
    let mut outcomes = Vec::new();
    for op in ops {
        BODY.with(|b| b.borrow_mut().clear());
        let mut entries = Vec::new();
        let op = op.as_list()?;
        let (outcome, logs) = eos_log::capture(eos_log::Level::Trace, || script.operation(op));
        match outcome? {
            Ok(result) => entries.push(("result".to_owned(), result)),
            Err(e) => entries.push((
                "raises".to_owned(),
                Value::list([Value::from(e.kind.name()), Value::from(e.message.as_str())]),
            )),
        }
        entries.push((
            "body".to_owned(),
            Value::List(BODY.with(|b| b.borrow().clone())),
        ));
        entries.push(("state".to_owned(), script.state()?));
        let logs = logs
            .into_iter()
            .map(|record| Value::list([record.level.name(), record.message.as_str()]))
            .collect();
        entries.push(("logs".to_owned(), Value::List(logs)));
        outcomes.push(Value::Map(entries.into_iter().collect::<Map>()));
    }
    Ok(Value::List(outcomes))
}

#[test]
fn memory_script() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/cache/memory/run_memory_script")?.calls {
        let outcomes = run_script(call.arg("ops")?.as_list()?)?;
        report.add(call.compare_result(outcomes));
    }
    report.finish();
    Ok(())
}

/// A `Value::Float` NaN has no identity: it is a new NaN object in every call, which
/// the reference never finds again (the first NaN of `run_memory_script`).
#[test]
fn float_nan_is_a_new_object_every_time() {
    let registry = Registry::new();
    let decorated = cache_energy_management(&registry, "f").unwrap_or_else(|e| panic!("{e:?}"));
    for _ in 0..2 {
        let result = decorated.call(&registry, &[Py::Float(f64::NAN)], &[], |_, _| Ok(Py::None));
        assert!(result.is_ok());
    }
    let state = store_vars(&registry).lock().clone();
    assert_eq!(
        (state.miss_count, state.hit_count, state.cache.len()),
        (2, 0, 2)
    );
}

/// `locks.pop(key, None)` of cachebox finds the key by identity; a `Value::Float` NaN
/// equals nothing, so the port retires the lock it made itself. Ten fresh NaNs leave as
/// many locks as the recorded script does (none), with real NaNs instead of the script's
/// stand-ins.
#[test]
fn fresh_float_nans_leave_no_locks() -> Result<(), Error> {
    let case = Case::load("core/cache/memory/run_memory_script")?;
    let call = case
        .calls
        .iter()
        .find(|c| c.label.starts_with("fresh NaNs"))
        .ok_or_else(|| bad("no fresh NaN script"))?;
    let locks: Vec<i64> = call
        .result()
        .ok_or_else(|| bad("no result"))?
        .as_list()?
        .iter()
        .zip(call.arg("ops")?.as_list()?)
        .filter(|(_, op)| {
            op.as_list()
                .ok()
                .and_then(|o| o.first())
                .and_then(|k| k.as_str().ok())
                == Some("locks")
        })
        .map(|(outcome, _)| outcome.get("result")?.as_i64())
        .collect::<Result<_, _>>()?;
    let registry = Registry::new();
    let decorated = cache_energy_management(&registry, "f").map_err(|e| bad(e.message))?;
    for _ in 0..10 {
        decorated
            .call(&registry, &[Py::Float(f64::NAN)], &[], |_, _| Ok(Py::None))
            .map_err(|e| bad(e.message))?;
    }
    let after_calls = i64::try_from(decorated.key_locks()).unwrap_or(-1);
    CacheEnergyManagementStore::clear(&registry);
    let after_clear = i64::try_from(decorated.key_locks()).unwrap_or(-1);
    assert_eq!(vec![after_calls, after_clear], locks);
    Ok(())
}

/// Threads that miss one key at once: the body runs once (`_cached_wrapper` of
/// cachebox: a lock per key, the cache read again under it), and if it raises, the
/// threads that waited raise its error without running the body (`pending_errors`).
fn concurrent_misses(fails: bool) -> (usize, Vec<PyResult<Py>>) {
    use std::sync::Barrier;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let registry = Arc::new(Registry::new());
    let decorated =
        Arc::new(cache_energy_management(&registry, "slow").unwrap_or_else(|e| panic!("{e:?}")));
    let runs = Arc::new(AtomicUsize::new(0));
    let barrier = Arc::new(Barrier::new(6));
    let handles: Vec<_> = (0..6)
        .map(|_| {
            let (registry, decorated, runs, barrier) = (
                registry.clone(),
                decorated.clone(),
                runs.clone(),
                barrier.clone(),
            );
            std::thread::spawn(move || {
                barrier.wait();
                decorated.call(&registry, &[Py::Int(Int::Small(1))], &[], |_, _| {
                    runs.fetch_add(1, Ordering::SeqCst);
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    if fails {
                        Err(PyError::value("slow failed"))
                    } else {
                        Ok(Py::Int(Int::Small(2)))
                    }
                })
            })
        })
        .collect();
    let results = handles
        .into_iter()
        .map(|h| {
            h.join()
                .unwrap_or_else(|_| Err(PyError::value("thread panicked")))
        })
        .collect();
    (runs.load(Ordering::SeqCst), results)
}

#[test]
fn concurrent_misses_run_the_body_once() {
    let (runs, results) = concurrent_misses(false);
    assert_eq!(runs, 1);
    assert!(
        results
            .iter()
            .all(|r| matches!(r, Ok(Py::Int(Int::Small(2)))))
    );
}

#[test]
fn concurrent_misses_share_the_error() {
    let (runs, results) = concurrent_misses(true);
    assert_eq!(runs, 1);
    assert!(
        results
            .iter()
            .all(|r| r.as_ref().is_err_and(|e| e.message == "slow failed"))
    );
}
