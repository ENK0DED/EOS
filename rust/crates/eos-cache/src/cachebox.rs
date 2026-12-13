//! The parts of cachebox 6.2.11 that `core/cache.py` uses: `LRUCache`, `make_key` and
//! the `cached` wrapper with its per-key locks (`cachebox/utils.py`,
//! `cachebox/_wrappers.py`, the Rust core `_core.LRUCache`).
//!
//! Keys and values are Python objects of eos-pydantic ([`Value`]): a key is found by
//! Python's `hash` and `==` (`1`, `1.0` and `True` are one key; `-0.0` and `0.0` too), and
//! an unhashable key raises `TypeError: unhashable type: 'list'` at the lookup.
//! Objects compared by identity (functions, `object()` sentinels, instances without
//! `__eq__`) are [`PyObject`]s.

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eos_pydantic::value::{ExtObject, ExtValue, PyErrorValue, Value, py_hash, try_py_eq};
use eos_time::error::{Kind, PyError, PyResult};

/// `cachebox.EVENT_MISS`.
pub const EVENT_MISS: i64 = 1;
/// `cachebox.EVENT_HIT`.
pub const EVENT_HIT: i64 = 2;

/// An object compared by identity: equal only to itself, hashed by its id.
#[derive(Debug, Clone)]
pub struct PyObject {
    id: u64,
    type_name: String,
    label: String,
}

fn next_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl PyObject {
    /// A new object of the class `type_name`; `label` names it in [`PyObject::label`]
    /// (its `repr()` holds an address in Python and is not reproduced).
    #[must_use]
    pub fn new_value(type_name: &str, label: &str) -> Value {
        Value::Ext(ExtValue(Arc::new(Self {
            id: next_id(),
            type_name: type_name.to_owned(),
            label: label.to_owned(),
        })))
    }

    /// The label the object was made with (`f` of a function, `"<KWDS_MARK>"`).
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The identity of the object, unique in the process.
    #[must_use]
    pub fn id(&self) -> u64 {
        self.id
    }

    /// The object behind a value, if it is one.
    #[must_use]
    pub fn of(value: &Value) -> Option<&PyObject> {
        match value {
            Value::Ext(ext) => ext.0.as_any().downcast_ref::<PyObject>(),
            _ => None,
        }
    }
}

impl ExtObject for PyObject {
    fn type_name(&self) -> &str {
        &self.type_name
    }
    fn repr(&self) -> String {
        // Python writes the address: `<function f at 0x7f...>`.
        format!("<{} {}>", self.type_name, self.label)
    }
    fn str(&self) -> String {
        self.repr()
    }
    fn equals(&self, other: &dyn ExtObject) -> bool {
        other
            .as_any()
            .downcast_ref::<PyObject>()
            .is_some_and(|o| o.id == self.id)
    }
    fn is_instance_of(&self, class: &str) -> bool {
        class == self.type_name || class == "object"
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
    fn py_hash(&self) -> Option<i64> {
        // `object.__hash__` is the id rotated by 4 bits; any value of the id serves.
        i64::try_from(self.id).ok()
    }
}

/// The `_KWDS_MARK = object()` of `cachebox/utils.py`: one object for the process.
#[must_use]
pub fn kwds_mark() -> Value {
    static MARK: std::sync::OnceLock<Value> = std::sync::OnceLock::new();
    MARK.get_or_init(|| PyObject::new_value("object", "<KWDS_MARK>"))
        .clone()
}

/// `cachebox.make_key(*args, **kwds)`: a single `int` or `str` argument as it is
/// (exactly these types: not a `bool`), else the tuple of the arguments, followed by the
/// mark and the keyword arguments as key, value, ... in their order.
#[must_use]
pub fn make_key(args: &[Value], kwds: &[(String, Value)]) -> Value {
    if kwds.is_empty() {
        if let [single @ (Value::Int(_) | Value::Str(_))] = args {
            return single.clone();
        }
        return Value::Tuple(args.to_vec());
    }
    let mut key = args.to_vec();
    key.push(kwds_mark());
    for (name, value) in kwds {
        key.push(Value::Str(name.clone()));
        key.push(value.clone());
    }
    Value::Tuple(key)
}

/// An exception of eos-pydantic's comparisons as an exception of this crate.
#[must_use]
pub fn py_error(e: PyErrorValue) -> PyError {
    let kind = match e.class.as_str() {
        "TypeError" => Kind::TypeError,
        "ValueError" => Kind::ValueError,
        "KeyError" => Kind::KeyError,
        "AttributeError" => Kind::AttributeError,
        "OverflowError" => Kind::OverflowError,
        _ => {
            return PyError::new(
                Kind::NotImplementedError,
                format!("Not ported: {}: {}", e.class, e.message),
            );
        }
    };
    PyError::new(kind, e.message)
}

/// The type in `TypeError: unhashable type: '{type}'` that `hash(value)` raises, `None`
/// for a hashable value: `eos_pydantic::value::unhashable_type` (a list, a dict, a set, a
/// model that is not frozen, or the first such value in a tuple or among the field values
/// of a frozen model) with a stack of its own, as nested tuples may be deeper than the
/// thread's stack allows for a recursion.
#[must_use]
pub fn unhashable_type(value: &Value) -> Option<String> {
    let mut todo = vec![value];
    while let Some(value) = todo.pop() {
        match value {
            Value::List(_) | Value::Dict(_) | Value::Set(_) => return Some(value.type_name()),
            Value::Tuple(items) => todo.extend(items.iter().rev()),
            Value::Model(model) if !model.class.config.frozen => {
                return Some(model.class.name.clone());
            }
            Value::Model(model) => todo.extend(
                model
                    .dict
                    .iter()
                    .filter(|(key, _)| model.class.field(key).is_some())
                    .map(|(_, value)| value)
                    .rev(),
            ),
            _ => {}
        }
    }
    None
}

/// `hash(key)`.
///
/// # Errors
///
/// `TypeError: unhashable type: '<type>'` for a list, dict or set, also inside a tuple
/// (the first one); `NotImplementedError` for an object whose hash the port does not
/// compute.
pub fn hash_key(key: &Value) -> PyResult<i64> {
    if let Some(type_name) = unhashable_type(key) {
        return Err(PyError::type_error(format!(
            "unhashable type: '{type_name}'"
        )));
    }
    py_hash(key).ok_or_else(|| {
        PyError::new(
            Kind::NotImplementedError,
            format!("Not ported: hash() of a {}", key.type_name()),
        )
    })
}

/// `bool(value)` of a Python object.
#[must_use]
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::None => false,
        Value::Bool(b) => *b,
        Value::Int(int) => int.to_big().sign() != num_bigint::Sign::NoSign,
        Value::Float(f) => *f != 0.0,
        Value::Str(s) => !s.is_empty(),
        Value::Bytes(b) => !b.is_empty(),
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            !items.is_empty()
        }
        Value::Dict(dict) => !dict.is_empty(),
        _ => true,
    }
}

/// `cachebox.LRUCache(maxsize, capacity=...)`: entries in the order of their last use,
/// the least recently used first. A lookup (`[]`, `get`, `in`) and a write move the key to
/// the back; an insert of a new key into a full cache drops the front entry first.
#[derive(Debug, Clone)]
pub struct LruCache {
    maxsize: usize,
    /// (key, hash, value), least recently used first.
    entries: Vec<(Value, i64, Value)>,
}

impl LruCache {
    /// `LRUCache(maxsize)`; `0` is `sys.maxsize`.
    #[must_use]
    pub fn new(maxsize: usize) -> Self {
        Self {
            maxsize: if maxsize == 0 { usize::MAX } else { maxsize },
            entries: Vec::new(),
        }
    }

    fn position(&self, key: &Value, hash: i64) -> PyResult<Option<usize>> {
        for (index, (stored, stored_hash, _)) in self.entries.iter().enumerate() {
            if *stored_hash == hash && try_py_eq(stored, key).map_err(py_error)? {
                return Ok(Some(index));
            }
        }
        Ok(None)
    }

    /// `cache[key]` (and `get`, `in`): the value, the key moved to the back; `None` if it
    /// is missing (`KeyError` of the reference).
    ///
    /// # Errors
    ///
    /// See [`hash_key`].
    pub fn lookup(&mut self, key: &Value) -> PyResult<Option<Value>> {
        let hash = hash_key(key)?;
        let Some(index) = self.position(key, hash)? else {
            return Ok(None);
        };
        let entry = self.entries.remove(index);
        let value = entry.2.clone();
        self.entries.push(entry);
        Ok(Some(value))
    }

    /// `cache.insert(key, value)` and `cache[key] = value`: the previous value of the key.
    /// The new key replaces the stored one (`1.0` after `1`), unlike a `dict`.
    ///
    /// # Errors
    ///
    /// See [`hash_key`].
    pub fn insert(&mut self, key: Value, value: Value) -> PyResult<Option<Value>> {
        let hash = hash_key(&key)?;
        if let Some(index) = self.position(&key, hash)? {
            let (_, _, previous) = self.entries.remove(index);
            self.entries.push((key, hash, value));
            return Ok(Some(previous));
        }
        if self.entries.len() >= self.maxsize {
            self.entries.remove(0);
        }
        self.entries.push((key, hash, value));
        Ok(None)
    }

    /// `len(cache)`.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// `len(cache) == 0`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `cache.maxsize`.
    #[must_use]
    pub fn maxsize(&self) -> usize {
        self.maxsize
    }

    /// `cache.clear()`.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// The keys, least recently used first (`cache.keys()`).
    pub fn keys(&self) -> impl Iterator<Item = &Value> {
        self.entries.iter().map(|(key, _, _)| key)
    }

    /// `repr(cache)`: `cachebox._core.LRUCache[maxsize=100]({1:2, ...})`, the entries in
    /// their order, key and value by `repr` without a space after the colon.
    ///
    /// # Errors
    ///
    /// The exception of a `repr`.
    pub fn repr(&self) -> PyResult<String> {
        let maxsize = if self.maxsize == usize::MAX {
            // `sys.maxsize`.
            i64::MAX.to_string()
        } else {
            self.maxsize.to_string()
        };
        let mut items = Vec::with_capacity(self.entries.len());
        for (key, _, value) in &self.entries {
            items.push(format!(
                "{}:{}",
                key.try_repr().map_err(py_error)?,
                value.try_repr().map_err(py_error)?
            ));
        }
        Ok(format!(
            "cachebox._core.LRUCache[maxsize={maxsize}]({{{}}})",
            items.join(", ")
        ))
    }
}
