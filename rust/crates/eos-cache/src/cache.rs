//! `src/akkudoktoreos/core/cache.py`: the in-memory store of an energy management run
//! (`CacheEnergyManagementStore`, `cache_energy_management`), the file store
//! ([`filestore`]) and `cache_in_file` ([`infile`]); the code hash of a cached function is
//! in [`digest`].
//!
//! The class variables of `CacheEnergyManagementStore` are state of the process: they
//! live in the [`Registry`] ([`StoreVars`]) and outlive `reset_instance`, as class
//! variables outlive instances.

use std::sync::atomic::{AtomicI64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eos_pydantic::value::{Value, try_py_eq};
use eos_time::error::{Kind, PyError, PyResult};

use crate::cachebox::{
    EVENT_HIT, EVENT_MISS, LruCache, PyObject, hash_key, make_key, py_error, truthy,
};
use crate::coreabc::{Instance, Registry, Singleton, object_init};

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `CacheEnergyManagementStore`: the singleton; its state is in [`StoreVars`].
#[derive(Debug)]
pub struct CacheEnergyManagementStore;

impl Singleton for CacheEnergyManagementStore {
    fn class_name() -> &'static str {
        "CacheEnergyManagementStore"
    }
    fn blank() -> Self {
        Self
    }
}

/// The class variables of `CacheEnergyManagementStore`.
#[derive(Debug, Clone)]
pub struct StoreState {
    /// `cache`: `cachebox.LRUCache(maxsize=100, iterable=None, capacity=100)`.
    pub cache: LruCache,
    /// `last_event`: `EVENT_MISS`, `EVENT_HIT` or `None`.
    pub last_event: Option<i64>,
    /// `last_key` (`None` at the start).
    pub last_key: Value,
    /// `last_value` (`None` at the start).
    pub last_value: Value,
    /// `hit_count`.
    pub hit_count: i64,
    /// `miss_count`.
    pub miss_count: i64,
    /// `generation`: the number of `clear()` calls.
    pub generation: i64,
}

impl Default for StoreState {
    fn default() -> Self {
        Self {
            cache: LruCache::new(100),
            last_event: None,
            last_key: Value::None,
            last_value: Value::None,
            hit_count: 0,
            miss_count: 0,
            generation: 0,
        }
    }
}

/// [`StoreState`] behind the lock that stands for the GIL and cachebox's own lock.
#[derive(Debug, Default)]
pub struct StoreVars(Mutex<StoreState>);

impl StoreVars {
    /// The class variables, locked.
    pub fn lock(&self) -> MutexGuard<'_, StoreState> {
        lock(&self.0)
    }
}

/// The class variables of `CacheEnergyManagementStore` in `registry`.
#[must_use]
pub fn store_vars(registry: &Registry) -> Arc<StoreVars> {
    registry.class_vars::<StoreVars>()
}

impl CacheEnergyManagementStore {
    /// `CacheEnergyManagementStore()`: the singleton, initialized once.
    ///
    /// # Errors
    ///
    /// None for a construction without arguments (the only one the port has).
    pub fn new(registry: &Registry) -> PyResult<Arc<Instance<Self>>> {
        let instance = registry.singleton_new::<Self>();
        if instance.is_initialized() {
            return Ok(instance);
        }
        instance.mixin_init(|_| object_init(false))?;
        Ok(instance)
    }

    /// `store[key]`: the value, moved to the most recently used.
    ///
    /// # Errors
    ///
    /// `KeyError(key)` (its message is `repr(key)`) for a missing key, `TypeError` for an
    /// unhashable one.
    pub fn getitem(registry: &Registry, key: &Value) -> PyResult<Value> {
        let vars = store_vars(registry);
        let found = vars.lock().cache.lookup(key)?;
        match found {
            Some(value) => Ok(value),
            None => Err(PyError::new(
                Kind::KeyError,
                key.try_repr().map_err(py_error)?,
            )),
        }
    }

    /// `store[key] = value`.
    ///
    /// # Errors
    ///
    /// `TypeError` for an unhashable key.
    pub fn setitem(registry: &Registry, key: Value, value: Value) -> PyResult<()> {
        store_vars(registry).lock().cache.insert(key, value)?;
        Ok(())
    }

    /// `len(store)`.
    #[must_use]
    pub fn len(registry: &Registry) -> usize {
        store_vars(registry).lock().cache.len()
    }

    /// `repr(store)`: the `repr` of the cache.
    ///
    /// # Errors
    ///
    /// The exception of the `repr` of a key or value.
    pub fn repr(registry: &Registry) -> PyResult<String> {
        store_vars(registry).lock().cache.repr()
    }

    /// `store.clear()`: empties the cache, counts the generation and resets the last
    /// event, key and value and both counters.
    pub fn clear(registry: &Registry) {
        let vars = store_vars(registry);
        let mut state = vars.lock();
        state.cache.clear();
        state.generation += 1;
        state.last_event = None;
        state.last_key = Value::None;
        state.last_value = Value::None;
        state.miss_count = 0;
        state.hit_count = 0;
    }
}

/// `cache_energy_management_store_callback(event, key, value)`.
fn store_callback(state: &mut StoreState, event: i64, key: &Value, value: &Value) {
    state.last_event = Some(event);
    state.last_key = key.clone();
    state.last_value = value.clone();
    if event == EVENT_MISS {
        state.miss_count += 1;
    } else {
        state.hit_count += 1;
    }
}

/// `_Lock` of `cachebox/_wrappers.py`: a lock and the number of threads waiting for it.
#[derive(Debug, Default)]
struct KeyLock {
    lock: Mutex<()>,
    waiters: AtomicUsize,
}

impl KeyLock {
    /// `with lock:`: counts this thread as a waiter while it waits.
    fn enter(&self) -> MutexGuard<'_, ()> {
        self.waiters.fetch_add(1, Ordering::SeqCst);
        let guard = lock(&self.lock);
        self.waiters.fetch_sub(1, Ordering::SeqCst);
        guard
    }

    fn waiters(&self) -> usize {
        self.waiters.load(Ordering::SeqCst)
    }
}

/// A map by Python key (`cachebox.Cache(0)` of the locks, the dict `pending_errors`).
#[derive(Debug)]
struct KeyMap<T>(Vec<(Value, i64, T)>);

impl<T: Clone> KeyMap<T> {
    fn position(&self, key: &Value, hash: i64) -> PyResult<Option<usize>> {
        for (index, (stored, stored_hash, _)) in self.0.iter().enumerate() {
            if *stored_hash == hash && try_py_eq(stored, key).map_err(py_error)? {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }

    fn get(&self, key: &Value, hash: i64) -> PyResult<Option<T>> {
        Ok(self.position(key, hash)?.map(|i| self.0[i].2.clone()))
    }

    fn remove(&mut self, key: &Value, hash: i64) -> PyResult<()> {
        if let Some(index) = self.position(key, hash)? {
            self.0.remove(index);
        }
        Ok(())
    }

    fn set(&mut self, key: &Value, hash: i64, value: T) -> PyResult<()> {
        match self.position(key, hash)? {
            Some(index) => self.0[index].2 = value,
            None => self.0.push((key.clone(), hash, value)),
        }
        Ok(())
    }
}

/// A function decorated with `@cache_energy_management`: `cachebox.cached` on the
/// store's cache with the key `make_key(func, *args, **kwargs)` and the store's callback.
#[derive(Debug)]
pub struct CachedFunction {
    func: Value,
    locks: Mutex<KeyMap<Arc<KeyLock>>>,
    pending_errors: Mutex<KeyMap<PyError>>,
    hits: AtomicI64,
    misses: AtomicI64,
}

/// `cache_energy_management(func)` for the function `qualname`: a new function object
/// (its identity is part of every key). Decorating creates the store
/// (`CacheEnergyManagementStore().cache`).
///
/// # Errors
///
/// None for the store of the port (see [`CacheEnergyManagementStore::new`]).
pub fn cache_energy_management(registry: &Registry, qualname: &str) -> PyResult<CachedFunction> {
    CacheEnergyManagementStore::new(registry)?;
    Ok(CachedFunction {
        func: PyObject::new_value("function", qualname),
        locks: Mutex::new(KeyMap(Vec::new())),
        pending_errors: Mutex::new(KeyMap(Vec::new())),
        hits: AtomicI64::new(0),
        misses: AtomicI64::new(0),
    })
}

impl CachedFunction {
    /// The function object that starts every key.
    #[must_use]
    pub fn func(&self) -> &Value {
        &self.func
    }

    /// `len(locks)` of cachebox's wrapper: the per-key locks it holds now.
    #[must_use]
    pub fn key_locks(&self) -> usize {
        lock(&self.locks).0.len()
    }

    /// The hits and misses of this function (`cache_info()`).
    #[must_use]
    pub fn cache_info(&self) -> (i64, i64) {
        (
            self.hits.load(Ordering::SeqCst),
            self.misses.load(Ordering::SeqCst),
        )
    }

    /// A call of the decorated function with `args` and `kwargs` (in their order);
    /// `body` is the function itself and gets them without `cachebox__ignore`.
    ///
    /// A hit returns the stored value (the reference returns a shallow copy of a list,
    /// dict or set, and the stored object otherwise); a miss calls `body`, stores its
    /// result and returns it. Threads that miss one key at once wait for the first one;
    /// if it raises, those that waited raise its exception without calling `body`.
    ///
    /// # Errors
    ///
    /// `TypeError` for an unhashable argument (before `body` runs), or the error of
    /// `body` (nothing is stored then).
    pub fn call(
        &self,
        registry: &Registry,
        args: &[Value],
        kwargs: &[(String, Value)],
        body: impl FnOnce(&[Value], &[(String, Value)]) -> PyResult<Value>,
    ) -> PyResult<Value> {
        let mut kwargs = kwargs.to_vec();
        if let Some(index) = kwargs
            .iter()
            .position(|(name, _)| name == "cachebox__ignore")
        {
            let (_, ignore) = kwargs.remove(index);
            if truthy(&ignore) {
                return body(args, &kwargs);
            }
        }
        let mut key_args = Vec::with_capacity(args.len() + 1);
        key_args.push(self.func.clone());
        key_args.extend_from_slice(args);
        let key = make_key(&key_args, &kwargs);
        let vars = store_vars(registry);
        {
            let mut state = vars.lock();
            if let Some(result) = state.cache.lookup(&key)? {
                self.hits.fetch_add(1, Ordering::SeqCst);
                store_callback(&mut state, EVENT_HIT, &key, &result);
                return Ok(result);
            }
        }
        let hash = hash_key(&key)?;
        let key_lock = {
            let mut locks = lock(&self.locks);
            match locks.get(&key, hash)? {
                Some(found) => found,
                None => {
                    let created = Arc::new(KeyLock::default());
                    locks.set(&key, hash, created.clone())?;
                    created
                }
            }
        };
        let (event, result) = {
            let _held = key_lock.enter();
            let outcome = self.compute(registry, &key, hash, &key_lock, args, &kwargs, body);
            if key_lock.waiters() == 0 {
                // `locks.pop(key, None)` finds the key by identity: the entry of this
                // lock, also for a key that equals nothing (a NaN).
                lock(&self.locks)
                    .0
                    .retain(|(_, _, held)| !Arc::ptr_eq(held, &key_lock));
            }
            outcome?
        };
        store_callback(&mut vars.lock(), event, &key, &result);
        Ok(result)
    }

    #[allow(clippy::too_many_arguments)]
    fn compute(
        &self,
        registry: &Registry,
        key: &Value,
        hash: i64,
        key_lock: &KeyLock,
        args: &[Value],
        kwargs: &[(String, Value)],
        body: impl FnOnce(&[Value], &[(String, Value)]) -> PyResult<Value>,
    ) -> PyResult<(i64, Value)> {
        let pending = lock(&self.pending_errors).get(key, hash)?;
        if let Some(error) = pending {
            if key_lock.waiters() == 0 {
                lock(&self.pending_errors).remove(key, hash)?;
            }
            return Err(error);
        }
        let vars = store_vars(registry);
        let found = vars.lock().cache.lookup(key)?;
        if let Some(result) = found {
            self.hits.fetch_add(1, Ordering::SeqCst);
            return Ok((EVENT_HIT, result));
        }
        match body(args, kwargs) {
            Ok(result) => {
                vars.lock().cache.insert(key.clone(), result.clone())?;
                self.misses.fetch_add(1, Ordering::SeqCst);
                Ok((EVENT_MISS, result))
            }
            Err(error) => {
                if key_lock.waiters() > 0 {
                    lock(&self.pending_errors).set(key, hash, error.clone())?;
                }
                Err(error)
            }
        }
    }
}
