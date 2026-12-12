//! The model helpers of `akkudoktoreos/core/pydantic.py` (lines 1–955 and 1519–1540):
//! `deep_merge`, `merge_models`, `PydanticModelNestedValueMixin`, `PydanticBaseModel` and
//! the private attributes. `PydanticDateTimeData`, `PydanticDateTimeDataFrame` and
//! `PydanticDateTimeSeries` (lines 956–1499) are not part of this crate.
//!
//! How the port expresses what Python does with objects:
//!
//! - A model instance is a [`Value::Model`] the caller owns. The mixin's methods take it
//!   as `&Value` or, where Python changes it in place, as `&mut Value`; the walk of
//!   `_set_nested_value` keeps the path from the instance to the value it is at and
//!   changes that value in place, so what Python changes through a reference (a list it
//!   appends to, a nested model it assigns to) changes inside the instance here too.
//! - Python keeps the private state of `set_private_attr` in a module-level
//!   `WeakKeyDictionary` keyed by the instance (its hash, `hash(_uuid)`, and `==` with the
//!   instance that made the entry). The port keeps it in a [`PrivateStore`] the caller owns
//!   and passes, which compares with a copy of that instance (see there for what differs).
//! - A callback of `track_nested_value` is a Python function object: here a
//!   [`Value::Ext`] made by [`function`], so the registry of callbacks is a plain dict of
//!   lists as in Python, and `id(callback)` is the address of the shared object.
//! - `hash(instance)` is `hash(instance._uuid)`, the SipHash of Python's `str` hash under
//!   `PYTHONHASHSEED=0` ([`crate::pyhash`]); with another seed Python's value differs.

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eos_pydantic::model::{self, Error as ModelError};
use eos_pydantic::schema::{
    ComputedField, Config, Default as FieldDefault, ModelBuilder, ModelClass, ModelField,
};
use eos_pydantic::serialize::{self, DumpOptions};
use eos_pydantic::value::{
    Dict, ExtObject, ExtValue, ModelInstance, PyErrorValue, Value, model_eq, py_eq, py_hash,
};
use eos_time::pystr;

use crate::error::{PyError, PyResult};
use crate::hint::{Builtin, ClassRef, Hint, field_hint, type_repr};
use crate::owned::{Owned, dispose};
use crate::pyhash::str_hash;
use crate::pyjson;

// --------------------------------------------------------------------------------------
// The depth of values
// --------------------------------------------------------------------------------------

/// The deepest value the helpers copy, compare, write into or hand to `eos-pydantic`: the
/// number of nested containers (list, tuple, dict, set, frozenset, model; the value itself
/// counted, a scalar has none). Deeper values raise `RecursionError`.
///
/// Python has no such count: its helpers recurse until the interpreter's limits stop them,
/// at a depth that depends on the stack of the caller (`deep_merge` at about 1,000 nested
/// dicts, `merge_models` at about 500 levels of the update, which `copy.deepcopy` copies).
/// `eos-pydantic` clones, compares, drops and dumps values by recursion; on a thread with a
/// 2 MiB stack and without optimization its first operation to overflow does so at about
/// 930 nested models. 600 leaves room above every value [`pyjson::loads`] returns
/// ([`pyjson::LOADS_DEPTH_LIMIT`]) for the models that hold it.
pub const DEPTH_LIMIT: usize = 600;

/// `RecursionError: maximum recursion depth exceeded`.
fn recursion_error() -> PyError {
    PyError::new("RecursionError", "maximum recursion depth exceeded")
}

/// The number of nested containers of `value`, counted without recursion; a count above
/// `limit` stops the walk and is returned as `limit + 1`.
#[must_use]
pub fn depth(value: &Value, limit: usize) -> usize {
    let mut deepest = 0;
    let mut stack: Vec<(&Value, usize)> = vec![(value, 1)];
    while let Some((value, level)) = stack.pop() {
        match value {
            Value::List(items)
            | Value::Tuple(items)
            | Value::Set(items)
            | Value::FrozenSet(items) => {
                stack.extend(items.iter().map(|item| (item, level + 1)));
            }
            Value::Dict(dict) => {
                for (key, item) in dict.iter() {
                    stack.push((key, level + 1));
                    stack.push((item, level + 1));
                }
            }
            Value::Model(model) => {
                let pairs = model
                    .dict
                    .iter()
                    .chain(model.extra.iter().flatten())
                    .chain(model.private.iter().flatten());
                stack.extend(pairs.map(|(_, item)| (item, level + 1)));
            }
            _ => continue,
        }
        deepest = deepest.max(level);
        if deepest > limit {
            return limit + 1;
        }
    }
    deepest
}

/// `RecursionError` unless `value` placed below `above` containers stays within
/// [`DEPTH_LIMIT`].
fn check_depth(value: &Value, above: usize) -> PyResult<()> {
    let limit = DEPTH_LIMIT.saturating_sub(above);
    if depth(value, limit) > limit {
        return Err(recursion_error());
    }
    Ok(())
}

/// A copy of a value within [`DEPTH_LIMIT`].
fn checked_clone(value: &Value) -> PyResult<Value> {
    check_depth(value, 0)?;
    Ok(value.clone())
}

/// `str(value)` of a value within [`DEPTH_LIMIT`].
fn checked_str(value: &Value) -> PyResult<String> {
    check_depth(value, 0)?;
    Ok(value.str())
}

// --------------------------------------------------------------------------------------
// deep_merge, merge_models
// --------------------------------------------------------------------------------------

/// `deep_merge(source_data, update_data)`: dicts merged by key (the order and the key
/// objects of the source, new keys last), anything else replaced by the update.
///
/// The reference returns objects of its inputs (a value of the update is the same object
/// in the result, so a list the update holds twice is one list in the result); the port
/// returns copies, each value of the inputs copied at most once, and merges without
/// recursion.
///
/// # Errors
///
/// `RecursionError` of an input deeper than [`DEPTH_LIMIT`] (Python raises it for about
/// 1,000 nested dicts that both inputs share, and copies nothing).
pub fn deep_merge(source_data: &Value, update_data: &Value) -> PyResult<Value> {
    check_depth(source_data, 0)?;
    check_depth(update_data, 0)?;
    let (Value::Dict(source), Value::Dict(update)) = (source_data, update_data) else {
        return Ok(update_data.clone());
    };
    let mut frames = vec![MergeFrame::new(source, update, None)];
    loop {
        let Some(frame) = frames.last_mut() else {
            return Err(PyError::new("RuntimeError", "deep_merge lost its place"));
        };
        if let Some(&(key, source_value)) = frame.source.get(frame.next) {
            frame.next += 1;
            let merged = match frame.matched[frame.next - 1] {
                None => source_value.clone(),
                Some(position) => {
                    let update_value = frame.update[position].1;
                    if let (Value::Dict(inner_source), Value::Dict(inner_update)) =
                        (source_value, update_value)
                    {
                        let child = MergeFrame::new(inner_source, inner_update, Some(key.clone()));
                        frames.push(child);
                        continue;
                    }
                    update_value.clone()
                }
            };
            frame.out.insert(key.clone(), merged);
            continue;
        }
        for &position in &frame.added {
            let (key, value) = frame.update[position];
            frame.out.insert(key.clone(), value.clone());
        }
        let Some(done) = frames.pop() else {
            return Err(PyError::new("RuntimeError", "deep_merge lost its place"));
        };
        let merged = Value::Dict(done.out);
        match (frames.last_mut(), done.key) {
            (Some(parent), Some(key)) => parent.out.insert(key, merged),
            _ => return Ok(merged),
        }
    }
}

/// A pair of dicts `deep_merge` is merging.
struct MergeFrame<'a> {
    source: Vec<(&'a Value, &'a Value)>,
    update: Vec<(&'a Value, &'a Value)>,
    /// For each entry of the source, the position of the update's entry with an equal key.
    matched: Vec<Option<usize>>,
    /// The positions of the update's entries whose key the source does not have.
    added: Vec<usize>,
    /// The next entry of the source.
    next: usize,
    out: Dict,
    /// The key of this pair in the dict of the frame below.
    key: Option<Value>,
}

impl<'a> MergeFrame<'a> {
    fn new(source: &'a Dict, update: &'a Dict, key: Option<Value>) -> Self {
        let source: Vec<(&Value, &Value)> = source.iter().collect();
        let update: Vec<(&Value, &Value)> = update.iter().collect();
        let mut matched = vec![None; source.len()];
        let mut added = Vec::new();
        let all_str = source
            .iter()
            .chain(&update)
            .all(|(key, _)| matches!(key, Value::Str(_)));
        let by_text: HashMap<&str, usize> = if all_str {
            source
                .iter()
                .enumerate()
                .filter_map(|(position, (key, _))| key.as_str_like().map(|text| (text, position)))
                .collect()
        } else {
            HashMap::new()
        };
        for (position, (key, _)) in update.iter().enumerate() {
            let found = if all_str {
                key.as_str_like()
                    .and_then(|text| by_text.get(text).copied())
            } else {
                source.iter().position(|(existing, _)| py_eq(existing, key))
            };
            match found {
                Some(source_position) => matched[source_position] = Some(position),
                None => added.push(position),
            }
        }
        Self {
            source,
            update,
            matched,
            added,
            next: 0,
            out: Dict::new(),
            key,
        }
    }
}

/// `merge_models(source, update_dict)`: the source dumped with `exclude_unset=True` and
/// without computed fields, then [`deep_merge`] with the update.
///
/// Python merges a `copy.deepcopy` of the update: a list the update holds twice is one
/// list in the result, apart from the update's. The port's copies hold it twice.
///
/// # Errors
///
/// The errors of `model_dump` and of [`deep_merge`].
pub fn merge_models(source: &Value, update_dict: &Value) -> PyResult<Value> {
    let args = DumpArgs {
        options: DumpOptions {
            exclude_unset: true,
            ..DumpOptions::default()
        },
        exclude_computed_fields: Some(true),
        ..DumpArgs::default()
    };
    let source_dict = model_dump(source, &args)?;
    deep_merge(&source_dict, update_dict)
}

// --------------------------------------------------------------------------------------
// Objects of the reference that are no data: PydanticUndefined, functions
// --------------------------------------------------------------------------------------

/// `pydantic_core.PydanticUndefined`: the default of a required field, which
/// `reset_to_defaults` assigns.
#[derive(Debug)]
pub struct Undefined;

impl ExtObject for Undefined {
    fn type_name(&self) -> &str {
        "PydanticUndefinedType"
    }

    fn repr(&self) -> String {
        "PydanticUndefined".to_owned()
    }

    fn str(&self) -> String {
        "PydanticUndefined".to_owned()
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        other.as_any().is::<Self>()
    }

    fn is_instance_of(&self, class: &str) -> bool {
        class == "PydanticUndefinedType"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn json_str(&self) -> Option<String> {
        None
    }

    fn class_repr(&self) -> String {
        "<class 'pydantic_core._pydantic_core.PydanticUndefinedType'>".to_owned()
    }
}

/// `PydanticUndefined`.
#[must_use]
pub fn undefined() -> Value {
    Value::Ext(ExtValue(Arc::new(Undefined)))
}

/// Returns whether a value is `PydanticUndefined`.
#[must_use]
pub fn is_undefined(value: &Value) -> bool {
    matches!(value, Value::Ext(ext) if ext.0.as_any().is::<Undefined>())
}

/// The signature of a callback of `track_nested_value`:
/// `callback(model_instance, set_path, old_value, new_value)`.
pub type CallbackFn = dyn Fn(&Value, &str, &Value, &Value) -> PyResult<()> + Send + Sync;

/// A Python function object: a callback of `track_nested_value`.
pub struct Function(Arc<CallbackFn>);

impl std::fmt::Debug for Function {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Function")
    }
}

impl ExtObject for Function {
    fn type_name(&self) -> &str {
        "function"
    }

    fn repr(&self) -> String {
        format!("<function callback at {:#x}>", self as *const Self as usize)
    }

    fn str(&self) -> String {
        self.repr()
    }

    fn equals(&self, other: &dyn ExtObject) -> bool {
        std::ptr::eq(
            other.as_any() as *const dyn std::any::Any as *const (),
            self as *const Self as *const (),
        )
    }

    fn is_instance_of(&self, class: &str) -> bool {
        class == "function"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn json_str(&self) -> Option<String> {
        None
    }
}

/// A function object for `track_nested_value`; clones of the value are the same object.
pub fn function(
    func: impl Fn(&Value, &str, &Value, &Value) -> PyResult<()> + Send + Sync + 'static,
) -> Value {
    Value::Ext(ExtValue(Arc::new(Function(Arc::new(func)))))
}

/// `id(value)` of a function object.
fn function_id(value: &Value) -> Option<usize> {
    match value {
        Value::Ext(ext) if ext.0.as_any().is::<Function>() => {
            Some(Arc::as_ptr(&ext.0).cast::<()>() as usize)
        }
        _ => None,
    }
}

/// `callback(instance, set_path, old, new)`.
fn call(callback: &Value, instance: &Value, path: &str, old: &Value, new: &Value) -> PyResult<()> {
    match callback {
        Value::Ext(ext) => match ext.0.as_any().downcast_ref::<Function>() {
            Some(func) => (func.0)(instance, path, old, new),
            None => Err(not_callable(callback)),
        },
        _ => Err(not_callable(callback)),
    }
}

fn not_callable(value: &Value) -> PyError {
    PyError::type_error(format!("'{}' object is not callable", value.type_name()))
}

// --------------------------------------------------------------------------------------
// hash, private state
// --------------------------------------------------------------------------------------

/// Returns whether a class is a `PydanticBaseModel`: it has the private `_uuid`.
#[must_use]
pub fn is_base_model(class: &ModelClass) -> bool {
    class.private.iter().any(|(name, _)| name == "_uuid")
}

fn private_value<'a>(model: &'a ModelInstance, name: &str) -> Option<&'a Value> {
    model
        .private
        .as_ref()?
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

/// `hash(value)` of a value that a hash of the port covers: str, tuples of hashable
/// items (through this function), and the hashes of `eos-pydantic`.
fn value_hash(value: &Value) -> PyResult<i64> {
    if let Value::Str(text) = value {
        return Ok(str_hash(text));
    }
    if let Value::Tuple(items) = value {
        // Iterative over nested tuples: the hashes of the items are computed from the
        // innermost tuple outwards.
        return tuple_value_hash(items);
    }
    if let Some(hash) = py_hash(value) {
        return Ok(hash);
    }
    match value {
        Value::List(_) | Value::Dict(_) | Value::Set(_) => Err(PyError::type_error(format!(
            "unhashable type: '{}'",
            value.type_name()
        ))),
        Value::Model(_) => model_hash(value),
        other => Err(PyError::unported(format!(
            "hash() of a {} is not ported",
            other.type_name()
        ))),
    }
}

/// `hash(items)` of a tuple, without recursion over nested tuples.
fn tuple_value_hash(items: &[Value]) -> PyResult<i64> {
    // A frame per open tuple: its items and the hashes of the items done so far.
    let mut frames: Vec<(&[Value], Vec<i64>)> = vec![(items, Vec::with_capacity(items.len()))];
    loop {
        let Some((items, lanes)) = frames.last_mut() else {
            return Err(PyError::new(
                "RuntimeError",
                "the hash of a tuple lost its place",
            ));
        };
        let Some(item) = items.get(lanes.len()) else {
            let hash = crate::pyhash::tuple_hash(lanes);
            frames.pop();
            match frames.last_mut() {
                Some((_, outer)) => outer.push(hash),
                None => return Ok(hash),
            }
            continue;
        };
        if let Value::Tuple(inner) = item {
            frames.push((inner, Vec::with_capacity(inner.len())));
            continue;
        }
        let hash = value_hash(item)?;
        lanes.push(hash);
    }
}

/// `hash(instance)`: `PydanticBaseModel.__hash__` is `hash(self._uuid)`.
///
/// # Errors
///
/// `TypeError: unhashable type` of a model that is not a `PydanticBaseModel` (`BaseModel`
/// sets `__hash__` to `None`) or of a `_uuid` that has no hash; `AttributeError` of an
/// instance without `_uuid`; `Unported` for the hash pydantic generates for a frozen
/// `BaseModel` and for values whose hash the port does not compute.
pub fn model_hash(instance: &Value) -> PyResult<i64> {
    let Value::Model(model) = instance else {
        return value_hash(instance);
    };
    if is_base_model(&model.class) {
        let uuid = private_value(model, "_uuid").ok_or_else(|| no_attribute(model, "_uuid"))?;
        return value_hash(uuid);
    }
    if model.class.config.frozen {
        return Err(PyError::unported(
            "the hash pydantic generates for a frozen model is not ported",
        ));
    }
    Err(PyError::type_error(format!(
        "unhashable type: '{}'",
        model.class.name
    )))
}

/// The private state of `set_private_attr`, `get_private_attr` and `del_private_attr`
/// (the module-level `_model_private_state` of the reference), owned by the caller.
///
/// Python keeps the state in a `WeakKeyDictionary`: an entry is keyed by the instance that
/// made it (the owner), found by `hash(instance)` (`hash(_uuid)`) and then by `==` with the
/// owner as it is at the time of the lookup, and dropped with the owner. A copy that shares
/// the `_uuid` (`model_copy`) finds the owner's entry while it compares equal to the owner,
/// and makes an entry of its own once it differs.
///
/// The store cannot see the owner: the caller owns the instance, and `eos-pydantic` gives
/// no handle that several owners share. An entry keeps instead the owner's identity (the
/// address of its `ModelInstance`) and a copy of the owner (a snapshot), made when the
/// store last saw the owner: at [`PrivateStore::set`] and [`PrivateStore::del`] through
/// the owner, at [`track_nested_value`] and [`set_nested_value`] on it. A lookup takes the
/// first entry, in the order they were made, with an equal `_uuid` whose owner is the
/// instance itself or whose snapshot is equal to it.
///
/// What remains different from Python:
///
/// - A change the store does not see (`model::setattr` by the caller) leaves the snapshot
///   behind. Python: `set_private_attr(a, "k", 1); a.x = 2; get_private_attr(copy_of_a_before,
///   "k")` is `None` (the copy is no longer equal to `a`); here it is `1` (the copy is equal
///   to the snapshot).
/// - An entry lives as long as the store, not as long as its owner: after the owner is
///   dropped, an equal copy still finds it (Python: the entry is gone), unless the caller
///   calls [`PrivateStore::forget`] for the owner first. A new instance at the address of a
///   dropped owner, with the same `_uuid`, counts as the owner.
///
/// The exact behaviour would need a model instance behind a shared handle (an `Arc` with
/// interior mutability in `eos-pydantic`'s `Value`), so that an entry could hold a `Weak`
/// reference to its owner, compare with the owner's current state and end with it.
///
/// The store owns the attributes it is given, of any depth, and takes them apart without
/// recursion when it lets go of them (replaced, deleted, forgotten, the store dropped); a
/// default of [`PrivateStore::get`] that is not returned too. It has no `Clone`: a copy of
/// a deep attribute would recurse.
#[derive(Debug, Default)]
pub struct PrivateStore {
    entries: Vec<Entry>,
}

/// An entry of the [`PrivateStore`].
#[derive(Debug)]
struct Entry {
    /// The `_uuid` of the owner (the value itself for a value that is no model).
    uuid: Value,
    /// The address of the owner's `ModelInstance`.
    owner: Option<usize>,
    /// The owner when the store last saw it.
    snapshot: Owned,
    /// The private attributes.
    attrs: Vec<(String, Owned)>,
}

/// The identity of an instance: the address of its `ModelInstance`, which stays where it
/// is while the `Value` holding it moves.
fn identity(instance: &Value) -> Option<usize> {
    match instance {
        Value::Model(model) => Some(std::ptr::from_ref::<ModelInstance>(model) as usize),
        _ => None,
    }
}

/// The key of an instance in the store: its `_uuid`, after `hash(instance)` succeeded.
fn store_key(instance: &Value) -> PyResult<Value> {
    model_hash(instance)?;
    match instance {
        Value::Model(model) => checked_clone(
            private_value(model, "_uuid").ok_or_else(|| no_attribute(model, "_uuid"))?,
        ),
        other => checked_clone(other),
    }
}

/// `snapshot == instance`: `BaseModel.__eq__` of two models.
fn same_state(snapshot: &Value, instance: &Value) -> PyResult<bool> {
    check_depth(snapshot, 0)?;
    check_depth(instance, 0)?;
    Ok(match (snapshot, instance) {
        (Value::Model(x), Value::Model(y)) => model_eq(x, y),
        (x, y) => py_eq(x, y),
    })
}

impl PrivateStore {
    /// An empty store.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The position of the entry of an instance (see [`PrivateStore`]).
    fn find(&self, instance: &Value) -> PyResult<Option<usize>> {
        let uuid = store_key(instance)?;
        let address = identity(instance);
        for (position, entry) in self.entries.iter().enumerate() {
            if !py_eq(&entry.uuid, &uuid) {
                continue;
            }
            if (address.is_some() && entry.owner == address)
                || same_state(entry.snapshot.get(), instance)?
            {
                return Ok(Some(position));
            }
        }
        Ok(None)
    }

    /// The position of the entry of an instance, made if there is none.
    fn find_or_make(&mut self, instance: &Value) -> PyResult<usize> {
        if let Some(position) = self.find(instance)? {
            return Ok(position);
        }
        self.entries.push(Entry {
            uuid: store_key(instance)?,
            owner: identity(instance),
            snapshot: Owned::new(checked_clone(instance)?),
            attrs: Vec::new(),
        });
        Ok(self.entries.len() - 1)
    }

    /// Copies the instance into the snapshots of the entries it owns.
    fn refresh(&mut self, instance: &Value) -> PyResult<()> {
        let Some(address) = identity(instance) else {
            return Ok(());
        };
        for entry in &mut self.entries {
            if entry.owner == Some(address) {
                entry.snapshot = Owned::new(checked_clone(instance)?);
            }
        }
        Ok(())
    }

    /// The owner at `before` is now at `after` (`eos-pydantic` may build an instance again
    /// on an assignment).
    fn moved(&mut self, before: Option<usize>, after: Option<usize>) {
        if before == after {
            return;
        }
        for entry in &mut self.entries {
            if before.is_some() && entry.owner == before {
                entry.owner = after;
            }
        }
    }

    /// Whether an entry with the `_uuid` of the instance holds callbacks of
    /// `track_nested_value`.
    fn may_call_back(&self, instance: &Value) -> bool {
        let uuid = match instance {
            Value::Model(model) => private_value(model, "_uuid"),
            other => Some(other),
        };
        uuid.is_some_and(|uuid| {
            self.entries.iter().any(|entry| {
                py_eq(&entry.uuid, uuid) && entry.attrs.iter().any(|(name, _)| name == CALLBACKS)
            })
        })
    }

    /// `set_private_attr(model, key, value)`.
    ///
    /// # Errors
    ///
    /// The `TypeError` of an instance without a hash (see [`model_hash`]); `RecursionError`
    /// of an instance deeper than [`DEPTH_LIMIT`].
    pub fn set(&mut self, instance: &Value, key: &str, value: Value) -> PyResult<()> {
        let value = Owned::new(value);
        let position = self.find_or_make(instance)?;
        let attrs = &mut self.entries[position].attrs;
        match attrs.iter_mut().find(|(name, _)| name == key) {
            Some(entry) => entry.1 = value,
            None => attrs.push((key.to_owned(), value)),
        }
        self.refresh(instance)
    }

    /// `get_private_attr(model, key, default)`.
    ///
    /// # Errors
    ///
    /// The `TypeError` of an instance without a hash; `RecursionError` of an instance or a
    /// value deeper than [`DEPTH_LIMIT`].
    pub fn get(&self, instance: &Value, key: &str, default: Value) -> PyResult<Value> {
        let default = Owned::new(default);
        let Some(position) = self.find(instance)? else {
            return Ok(default.into_inner());
        };
        match self.entries[position]
            .attrs
            .iter()
            .find(|(name, _)| name == key)
        {
            Some((_, value)) => checked_clone(value.get()),
            None => Ok(default.into_inner()),
        }
    }

    /// `del_private_attr(model, key)`.
    ///
    /// # Errors
    ///
    /// The `TypeError` of an instance without a hash; `RecursionError` of an instance
    /// deeper than [`DEPTH_LIMIT`].
    pub fn del(&mut self, instance: &Value, key: &str) -> PyResult<()> {
        if let Some(position) = self.find(instance)? {
            self.entries[position].attrs.retain(|(name, _)| name != key);
        }
        self.refresh(instance)
    }

    /// Drops the entries the instance owns: what Python does when the owner is garbage
    /// collected. Call it before an instance with private state is dropped.
    pub fn forget(&mut self, instance: &Value) {
        let address = identity(instance);
        if address.is_some() {
            self.entries.retain(|entry| entry.owner != address);
        }
    }
}

// --------------------------------------------------------------------------------------
// getattr
// --------------------------------------------------------------------------------------

/// The dunder names of an instance of a pydantic model (`dir(instance)`, pydantic 2 of
/// `uv.lock`, the same for `BaseModel`, the mixin and `PydanticBaseModel`): attributes of the
/// class the port does not reproduce, apart from `__dict__` and `__signature__` (see
/// [`attribute`]).
const DUNDER_ATTRIBUTES: [&str; 71] = [
    "__abstractmethods__",
    "__annotations__",
    "__class__",
    "__class_getitem__",
    "__class_vars__",
    "__copy__",
    "__deepcopy__",
    "__delattr__",
    "__dict__",
    "__dir__",
    "__doc__",
    "__eq__",
    "__fields__",
    "__fields_set__",
    "__firstlineno__",
    "__format__",
    "__ge__",
    "__get_pydantic_core_schema__",
    "__get_pydantic_json_schema__",
    "__getattr__",
    "__getattribute__",
    "__getstate__",
    "__gt__",
    "__hash__",
    "__init__",
    "__init_subclass__",
    "__iter__",
    "__le__",
    "__lt__",
    "__module__",
    "__ne__",
    "__new__",
    "__pretty__",
    "__private_attributes__",
    "__pydantic_complete__",
    "__pydantic_computed_fields__",
    "__pydantic_core_schema__",
    "__pydantic_custom_init__",
    "__pydantic_decorators__",
    "__pydantic_extra__",
    "__pydantic_extra_info__",
    "__pydantic_fields__",
    "__pydantic_fields_set__",
    "__pydantic_generic_metadata__",
    "__pydantic_init_subclass__",
    "__pydantic_on_complete__",
    "__pydantic_parent_namespace__",
    "__pydantic_post_init__",
    "__pydantic_private__",
    "__pydantic_root_model__",
    "__pydantic_serializer__",
    "__pydantic_setattr_handlers__",
    "__pydantic_validator__",
    "__reduce__",
    "__reduce_ex__",
    "__replace__",
    "__repr__",
    "__repr_args__",
    "__repr_name__",
    "__repr_recursion__",
    "__repr_str__",
    "__rich_repr__",
    "__setattr__",
    "__setstate__",
    "__signature__",
    "__sizeof__",
    "__slots__",
    "__static_attributes__",
    "__str__",
    "__subclasshook__",
    "__weakref__",
];

/// The other attributes of the class of every pydantic model (`dir(BaseModel())`).
const BASE_MODEL_ATTRIBUTES: [&str; 34] = [
    "_abc_impl",
    "_calculate_keys",
    "_copy_and_set_values",
    "_get_value",
    "_iter",
    "_setattr_handler",
    "construct",
    "copy",
    "dict",
    "from_orm",
    "json",
    "model_computed_fields",
    "model_config",
    "model_construct",
    "model_copy",
    "model_dump",
    "model_dump_json",
    "model_extra",
    "model_fields",
    "model_fields_set",
    "model_json_schema",
    "model_parametrized_name",
    "model_post_init",
    "model_rebuild",
    "model_validate",
    "model_validate_json",
    "model_validate_strings",
    "parse_file",
    "parse_obj",
    "parse_raw",
    "schema",
    "schema_json",
    "update_forward_refs",
    "validate",
];

/// The methods of `PydanticModelNestedValueMixin`, which a model has when it is a
/// `PydanticBaseModel` or registered with [`ClassInfo::mixin`].
const MIXIN_ATTRIBUTES: [&str; 7] = [
    "_get_key_types",
    "_initialize_value",
    "_set_nested_value",
    "_validate_path_structure",
    "get_nested_value",
    "set_nested_value",
    "track_nested_value",
];

/// The methods `PydanticBaseModel` adds.
const PYDANTIC_BASE_MODEL_ATTRIBUTES: [&str; 9] = [
    "_field_extra_dict",
    "field_deprecated",
    "field_description",
    "field_examples",
    "from_dict",
    "from_json",
    "reset_to_defaults",
    "to_dict",
    "to_json",
];

/// Whether `getattr(instance, name)` finds an attribute of the class (a method, a
/// validator, `model_config`, a dunder name), which the port does not reproduce.
fn is_class_attribute(class: &ModelClass, name: &str) -> bool {
    let base = is_base_model(class);
    DUNDER_ATTRIBUTES.contains(&name)
        || BASE_MODEL_ATTRIBUTES.contains(&name)
        || ((base || crate::hint::is_mixin(class)) && MIXIN_ATTRIBUTES.contains(&name))
        || (base && PYDANTIC_BASE_MODEL_ATTRIBUTES.contains(&name))
        || class.field_validators.iter().any(|v| v.name == name)
        || class.model_validators.iter().any(|v| v.name == name)
        || class.field_serializers.iter().any(|s| s.name == name)
}

fn no_attribute(model: &ModelInstance, name: &str) -> PyError {
    PyError::attribute(format!(
        "{} object has no attribute {}",
        pystr::repr(&model.class.name),
        pystr::repr(name)
    ))
}

/// What `getattr(instance, name)` finds, borrowed where the instance holds it.
enum Attribute<'a> {
    /// A field, private or extra attribute.
    Held(&'a Value),
    /// The value of a computed field.
    Computed(Value),
    /// `__dict__`: the fields as a dict.
    Fields(&'a ModelInstance),
}

/// `getattr(instance, name)` without a copy (see [`getattr`]).
fn attribute<'a>(model: &'a ModelInstance, name: &str) -> PyResult<Attribute<'a>> {
    let class = &model.class;
    if let Some(computed) = class.computed.iter().find(|c| c.name == name) {
        return Ok(Attribute::Computed((computed.func)(model)));
    }
    if name == "__dict__" {
        return Ok(Attribute::Fields(model));
    }
    if let Some((_, value)) = model.dict.iter().find(|(key, _)| key == name) {
        return Ok(Attribute::Held(value));
    }
    // `__signature__` is a `LazyClassAttribute` of pydantic (`_internal/_utils.py:311`): read
    // on an instance, it refuses.
    if name == "__signature__" {
        return Err(PyError::attribute(format!(
            "{} attribute of {} is class-only",
            pystr::repr(name),
            pystr::repr(&class.name)
        )));
    }
    if is_class_attribute(class, name) {
        return Err(PyError::unported(format!(
            "the class attribute {name:?} of {} is not ported",
            class.name
        )));
    }
    if class.private.iter().any(|(private, _)| private == name) {
        return private_value(model, name)
            .map(Attribute::Held)
            .ok_or_else(|| no_attribute(model, name).from_cause(PyError::key(name)));
    }
    if let Some(extra) = &model.extra
        && !extra.is_empty()
    {
        return extra
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| Attribute::Held(value))
            .ok_or_else(|| no_attribute(model, name).from_cause(PyError::key(name)));
    }
    Err(no_attribute(model, name))
}

/// `instance.__dict__`: a dict of the fields.
fn fields_dict(model: &ModelInstance) -> PyResult<Value> {
    let mut dict = Dict::new();
    for (name, value) in &model.dict {
        dict.insert(Value::Str(name.clone()), checked_clone(value)?);
    }
    Ok(Value::Dict(dict))
}

/// `getattr(instance, name)` of a pydantic model: a computed field, `__dict__` (a dict of
/// the fields), a field, a private attribute, an extra attribute (`BaseModel.__getattr__`).
///
/// # Errors
///
/// `AttributeError` of a name the instance does not have (from the `KeyError` of the
/// private or extra attributes, if it has some) and of `__signature__` (class-only);
/// `Unported` for an attribute of the class (a method, `model_config`, a dunder name of
/// `dir(instance)` other than `__dict__` and `__signature__`);
/// `RecursionError` of a value deeper than [`DEPTH_LIMIT`].
pub fn getattr(model: &ModelInstance, name: &str) -> PyResult<Value> {
    match attribute(model, name)? {
        Attribute::Held(value) => checked_clone(value),
        Attribute::Computed(value) => Ok(value),
        Attribute::Fields(model) => fields_dict(model),
    }
}

// --------------------------------------------------------------------------------------
// The nested-value mixin: types
// --------------------------------------------------------------------------------------

/// `PydanticModelNestedValueMixin._get_key_types(model, key)`: the types along a field,
/// `Optional` and `Union` unwrapped, `list` and `dict` kept as their origin, only the value
/// type of a dict.
///
/// # Errors
///
/// `TypeError` of a computed field or a name that is no field.
pub fn get_key_types(class: &ModelClass, key: &str) -> PyResult<Vec<Hint>> {
    let Some(annotation) = field_hint(class, key) else {
        if class.computed.iter().any(|c| c.name == key) {
            return Err(PyError::type_error(format!(
                "Field '{key}' of model '{}' is a read-only computed field and cannot be updated.",
                class.name
            )));
        }
        return Err(PyError::type_error(format!(
            "Field '{key}' does not exist in model '{}'.",
            class.name
        )));
    };
    let mut nested = Vec::new();
    let mut queue = std::collections::VecDeque::from([annotation]);
    while let Some(hint) = queue.pop_front() {
        match hint {
            Hint::Union(members) => {
                queue.extend(members.into_iter().filter(|member| !member.is_none_type()));
            }
            Hint::Generic {
                origin: Builtin::List,
                args,
                ..
            } => {
                nested.push(Hint::Class(ClassRef::Builtin(Builtin::List)));
                if let Some(first) = args.into_iter().next() {
                    queue.push_back(first);
                }
            }
            Hint::Generic {
                origin: Builtin::Dict,
                args,
                ..
            } => {
                nested.push(Hint::Class(ClassRef::Builtin(Builtin::Dict)));
                if args.len() == 2
                    && let Some(value) = args.into_iter().nth(1)
                {
                    queue.push_back(value);
                }
            }
            other => nested.push(other),
        }
    }
    Ok(nested)
}

/// `PydanticModelNestedValueMixin._initialize_value(type_hint)`: `[]` and `{}` for lists
/// and dicts, `model_construct()` for a model, `cls()` for another class.
///
/// # Errors
///
/// `TypeError` of a model or class that cannot be built without arguments and of a hint
/// that is no class; `Unported` for a class of another crate.
pub fn initialize_value(type_hint: &Hint) -> PyResult<Option<Value>> {
    match type_hint {
        Hint::Generic {
            origin: Builtin::List,
            ..
        } => Ok(Some(Value::List(Vec::new()))),
        Hint::Generic {
            origin: Builtin::Dict,
            ..
        } => Ok(Some(Value::Dict(Dict::new()))),
        Hint::Class(ClassRef::Model(class)) => {
            if class.root {
                return Err(PyError::type_error(format!(
                    "Failed to initialize model '{}': RootModel.model_construct() missing 1 \
                     required positional argument: 'root'",
                    class.name
                )));
            }
            Ok(Some(model::model_construct(class, Vec::new())))
        }
        Hint::Class(ClassRef::Builtin(builtin)) => Ok(match builtin {
            Builtin::NoneType => None,
            Builtin::Bool => Some(Value::Bool(false)),
            Builtin::Int => Some(Value::from(0)),
            Builtin::Float => Some(Value::Float(0.0)),
            Builtin::Str => Some(Value::Str(String::new())),
            Builtin::Bytes => Some(Value::Bytes(Vec::new())),
            Builtin::List => Some(Value::List(Vec::new())),
            Builtin::Dict => Some(Value::Dict(Dict::new())),
            Builtin::Tuple => Some(Value::Tuple(Vec::new())),
            Builtin::Set => Some(Value::Set(Vec::new())),
            Builtin::FrozenSet => Some(Value::FrozenSet(Vec::new())),
        }),
        Hint::Class(ClassRef::Enum(class)) => Err(PyError::type_error(format!(
            "Failed to initialize instance of '{}': EnumType.__call__() missing 1 required \
             positional argument: 'value'",
            class.name
        ))),
        Hint::Class(ClassRef::Ext(name)) => Err(PyError::unported(format!(
            "{name}() of _initialize_value is not ported"
        ))),
        Hint::Any => Err(PyError::type_error(
            "Failed to initialize instance of 'Any': Any cannot be instantiated",
        )),
        other => Err(PyError::type_error(format!(
            "Unsupported type hint '{}' for initialization.",
            other.repr()
        ))),
    }
}

/// `parent_key_types[position]`.
fn type_at(types: &[Hint], position: usize) -> PyResult<Hint> {
    types
        .get(position)
        .cloned()
        .ok_or_else(|| PyError::index("list index out of range"))
}

fn hints_repr(types: &[Hint]) -> String {
    format!(
        "[{}]",
        types.iter().map(Hint::repr).collect::<Vec<_>>().join(", ")
    )
}

fn keys_repr(keys: &[String]) -> String {
    format!(
        "[{}]",
        keys.iter()
            .map(|key| pystr::repr(key))
            .collect::<Vec<_>>()
            .join(", ")
    )
}

// --------------------------------------------------------------------------------------
// The nested-value mixin: list indices
// --------------------------------------------------------------------------------------

/// `int(key)` of a path segment.
#[derive(Debug, Clone, Copy)]
enum Index {
    /// Fits in an `i128`.
    Small(i128),
    /// Above `i128::MAX`.
    HugePositive,
    /// Below `i128::MIN`.
    HugeNegative,
}

fn parse_index(key: &str) -> PyResult<Index> {
    let int = pystr::int(key)?;
    Ok(match int.to_i128() {
        Some(small) => Index::Small(small),
        None if int.is_negative() => Index::HugeNegative,
        None => Index::HugePositive,
    })
}

impl Index {
    /// `len(model) > idx`.
    fn below_len(self, len: usize) -> bool {
        match self {
            Self::Small(index) => i128::try_from(len).is_ok_and(|len| len > index),
            Self::HugePositive => false,
            Self::HugeNegative => true,
        }
    }

    /// The position of `model[idx]`.
    fn position(self, len: usize) -> PyResult<usize> {
        let cannot_fit = || PyError::index("cannot fit 'int' into an index-sized integer");
        let Self::Small(index) = self else {
            return Err(cannot_fit());
        };
        let index = i64::try_from(index).map_err(|_| cannot_fit())?;
        let len = i64::try_from(len).map_err(|_| cannot_fit())?;
        let resolved = if index < 0 { index + len } else { index };
        if resolved < 0 || resolved >= len {
            return Err(PyError::index("list index out of range"));
        }
        usize::try_from(resolved).map_err(|_| cannot_fit())
    }
}

/// The message of an index that is no int.
fn invalid_index(
    key: &str,
    path: &str,
    parent: &str,
    parent_key: &[String],
    model: &str,
    error: &PyError,
) -> PyError {
    PyError::index(format!(
        "Invalid list index '{key}' at '{path}': key = '{key}'; parent = '{parent}', \
         parent_key = '{}'; model = '{model}'; {error}",
        keys_repr(parent_key),
    ))
}

/// How many items `_set_nested_value` appends to a list at most before it reports the
/// `MemoryError` Python reaches by appending until the memory is full.
pub const LIST_EXTENSION_LIMIT: usize = 1 << 20;

/// Whether `_set_nested_value` may extend a list of `len` items up to index `target`
/// (`target >= len`): it appends `target - len + 1` items.
fn extension_allowed(len: usize, target: usize) -> bool {
    target - len < LIST_EXTENSION_LIMIT
}

/// The index up to which `_set_nested_value` extends `items` for `index`, which is at or
/// beyond their end; `None` where it would append more than [`LIST_EXTENSION_LIMIT`]
/// items (Python's `MemoryError`).
fn extension_target(items: &[Value], index: &Index) -> Option<usize> {
    match index {
        Index::Small(target) => usize::try_from(*target).ok(),
        _ => None,
    }
    .filter(|target| extension_allowed(items.len(), *target))
}

// --------------------------------------------------------------------------------------
// The nested-value mixin: get, validate
// --------------------------------------------------------------------------------------

fn segments(path: &str) -> Vec<&str> {
    path.trim_matches('/').split('/').collect()
}

/// Where `get_nested_value` and `_validate_path_structure` are: a value of the instance,
/// a value made on the way (a computed field, an initialized value; owned, of any depth),
/// or `__dict__`.
enum Node<'a> {
    Held(&'a Value),
    Made(Owned),
    Fields(&'a ModelInstance),
}

impl Node<'_> {
    /// The value of a node that is no `__dict__`.
    fn value(&self) -> Option<&Value> {
        match self {
            Self::Held(value) => Some(value),
            Self::Made(value) => Some(value.get()),
            Self::Fields(_) => None,
        }
    }

    /// `str(node)`.
    fn str(&self) -> PyResult<String> {
        match self {
            Self::Held(value) => checked_str(value),
            Self::Made(value) => checked_str(value.get()),
            Self::Fields(model) => checked_str(&fields_dict(model)?),
        }
    }

    /// The node as a value of its own: a value of the instance is copied, a made value
    /// handed over as it is.
    fn into_value(self) -> PyResult<Value> {
        match self {
            Self::Held(value) => checked_clone(value),
            Self::Made(value) => Ok(value.into_inner()),
            Self::Fields(model) => fields_dict(model),
        }
    }
}

/// `node[key]` of a dict, `None` for a key it does not have (a made value is copied: the
/// walk of `_validate_path_structure` only meets values it initialized).
fn dict_item<'a>(node: &Node<'a>, key: &str) -> Option<Node<'a>> {
    match node {
        Node::Fields(model) => model
            .dict
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| Node::Held(value)),
        Node::Held(Value::Dict(dict)) => dict.get(&Value::Str(key.to_owned())).map(Node::Held),
        Node::Made(made) => match made.get() {
            Value::Dict(dict) => dict
                .get(&Value::Str(key.to_owned()))
                .map(|value| Node::Made(Owned::new(value.clone()))),
            _ => None,
        },
        Node::Held(_) => None,
    }
}

/// The list a node is, if it is one.
fn node_list<'n>(node: &'n Node<'_>) -> Option<&'n [Value]> {
    match node.value() {
        Some(Value::List(items)) => Some(items),
        _ => None,
    }
}

/// The dict a node is, if it is one.
fn is_dict(node: &Node<'_>) -> bool {
    matches!(node, Node::Fields(_)) || matches!(node.value(), Some(Value::Dict(_)))
}

/// The model a node is, if it is one.
fn node_model<'n>(node: &'n Node<'_>) -> Option<&'n ModelInstance> {
    match node.value() {
        Some(Value::Model(model)) => Some(model),
        _ => None,
    }
}

/// `item` of a list node at `position` (a made value is copied, see [`dict_item`]).
fn list_item<'a>(node: &Node<'a>, position: usize) -> Node<'a> {
    match node {
        Node::Held(Value::List(items)) => Node::Held(&items[position]),
        Node::Made(made) => match made.get() {
            Value::List(items) => Node::Made(Owned::new(items[position].clone())),
            _ => Node::Made(Owned::new(Value::None)),
        },
        _ => Node::Made(Owned::new(Value::None)),
    }
}

/// What a step of `get_nested_value` takes from a container.
enum Choice<'a> {
    /// The item at a position of a list.
    Position(usize),
    /// The item of a key of a dict.
    Key,
    /// An attribute of a model.
    Attribute(Attribute<'a>),
}

/// Where a step of `get_nested_value` goes from `value`, with the errors of Python.
fn choose<'a>(value: &'a Value, key: &str, path: &str) -> PyResult<Choice<'a>> {
    match value {
        Value::List(items) => parse_index(key)
            .and_then(|index| index.position(items.len()))
            .map(Choice::Position)
            .map_err(|error| {
                PyError::index(format!("Invalid list index at '{path}': {key}; {error}"))
            }),
        Value::Dict(dict) => match dict.get(&Value::Str(key.to_owned())) {
            Some(_) => Ok(Choice::Key),
            None => Err(PyError::key(&format!(
                "Invalid dict key at '{path}': {key}; {}",
                PyError::key(key)
            ))),
        },
        Value::Model(model) => attribute(model, key).map(Choice::Attribute),
        _ => Err(PyError::key(&format!("Key '{key}' not found in model."))),
    }
}

/// One step of `get_nested_value` on a value of the instance or `__dict__`: borrowed, a
/// computed field made.
fn get_step<'a>(node: &Node<'a>, key: &str, path: &str) -> PyResult<Node<'a>> {
    let value = match node {
        Node::Held(value) => *value,
        Node::Fields(_) => {
            return dict_item(node, key).ok_or_else(|| {
                PyError::key(&format!(
                    "Invalid dict key at '{path}': {key}; {}",
                    PyError::key(key)
                ))
            });
        }
        Node::Made(_) => {
            return Err(PyError::new(
                "RuntimeError",
                "a made value is walked by take_step",
            ));
        }
    };
    Ok(match (choose(value, key, path)?, value) {
        (Choice::Position(position), Value::List(items)) => Node::Held(&items[position]),
        (Choice::Key, Value::Dict(dict)) => dict
            .get(&Value::Str(key.to_owned()))
            .map_or(Node::Made(Owned::new(Value::None)), Node::Held),
        (Choice::Attribute(Attribute::Held(value)), _) => Node::Held(value),
        (Choice::Attribute(Attribute::Computed(value)), _) => Node::Made(Owned::new(value)),
        (Choice::Attribute(Attribute::Fields(model)), _) => Node::Fields(model),
        _ => return Err(PyError::new("RuntimeError", "the walk lost its place")),
    })
}

/// One step of `get_nested_value` on a value made on the way (the value of a computed
/// field): the item it goes to is taken out, the rest taken apart without recursion, so
/// that no step copies or recurses into what it leaves.
fn take_step(made: Owned, key: &str, path: &str) -> PyResult<Owned> {
    let taken = match choose(made.get(), key, path)? {
        Choice::Position(position) => Taken::Position(position),
        Choice::Key => Taken::Key,
        Choice::Attribute(Attribute::Computed(value)) => return Ok(Owned::new(value)),
        Choice::Attribute(Attribute::Fields(_)) => Taken::Fields,
        Choice::Attribute(Attribute::Held(value)) => match made.get() {
            Value::Model(model) => Taken::Held(
                model
                    .dict
                    .iter()
                    .chain(model.extra.iter().flatten())
                    .chain(model.private.iter().flatten())
                    .position(|(_, item)| std::ptr::eq(item, value)),
            ),
            _ => Taken::Held(None),
        },
    };
    let value = made.into_inner();
    let (found, rest) = match (taken, value) {
        (Taken::Position(position), Value::List(mut items)) => {
            let found = std::mem::replace(&mut items[position], Value::None);
            (Some(found), Value::List(items))
        }
        (Taken::Key, Value::Dict(dict)) => {
            let wanted = Value::Str(key.to_owned());
            let mut found = None;
            let mut rest = Vec::new();
            for (item_key, item) in dict.into_pairs() {
                if found.is_none() && py_eq(&item_key, &wanted) {
                    found = Some(item);
                } else {
                    rest.push(item);
                }
                rest.push(item_key);
            }
            (found, Value::List(rest))
        }
        (Taken::Fields, Value::Model(model)) => {
            let ModelInstance {
                dict,
                extra,
                private,
                ..
            } = *model;
            let fields = Value::Dict(Dict::from_str_pairs(dict));
            let rest = extra
                .into_iter()
                .flatten()
                .chain(private.into_iter().flatten());
            (
                Some(fields),
                Value::List(rest.map(|(_, item)| item).collect()),
            )
        }
        (Taken::Held(wanted), Value::Model(model)) => {
            let ModelInstance {
                dict,
                extra,
                private,
                ..
            } = *model;
            let mut found = None;
            let mut rest = Vec::new();
            let items = dict
                .into_iter()
                .chain(extra.into_iter().flatten())
                .chain(private.into_iter().flatten());
            for (index, (_, item)) in items.enumerate() {
                if Some(index) == wanted {
                    found = Some(item);
                } else {
                    rest.push(item);
                }
            }
            (found, Value::List(rest))
        }
        (_, other) => (None, other),
    };
    dispose(rest);
    found
        .map(Owned::new)
        .ok_or_else(|| PyError::new("RuntimeError", "the walk lost its place"))
}

/// The part of a made value [`take_step`] takes out.
enum Taken {
    Position(usize),
    Key,
    Fields,
    /// A field, extra or private attribute, by its position in the fields, the extra and
    /// the private attributes of the model.
    Held(Option<usize>),
}

/// `PydanticModelNestedValueMixin.get_nested_value(path)`: the value is copied once, at
/// the end of the path.
///
/// # Errors
///
/// `IndexError` and `KeyError` of a list index or dict key that is not there,
/// `AttributeError` of an attribute a model does not have, `KeyError` below a value that
/// is no container, `RecursionError` of a value deeper than [`DEPTH_LIMIT`].
pub fn get_nested_value(instance: &Value, path: &str) -> PyResult<Value> {
    walk(instance, path)?.into_value()
}

/// The walk of `get_nested_value`: the node at the end of the path, nothing copied.
fn walk<'a>(instance: &'a Value, path: &str) -> PyResult<Node<'a>> {
    let mut node = Node::Held(instance);
    for key in segments(path) {
        node = match node {
            Node::Made(made) => Node::Made(take_step(made, key, path)?),
            other => get_step(&other, key, path)?,
        };
    }
    Ok(node)
}

/// `PydanticModelNestedValueMixin._validate_path_structure(path)`: walks the path by the
/// types of the model, values that are `None` initialized on the way (new values; the
/// instance does not change and is not copied).
///
/// # Errors
///
/// `TypeError` of a name that is no field, `IndexError` of a list index that is no int or
/// below the list, `KeyError` below a value that is no container, the errors of
/// [`initialize_value`].
pub fn validate_path_structure(instance: &Value, path: &str) -> PyResult<()> {
    let elements = segments(path);
    let mut model = Node::Held(instance);
    // The last model on the way, for the message of an invalid list index.
    let mut parent: Option<Node<'_>> = None;
    let mut parent_key: Vec<String> = Vec::new();
    let mut parent_key_types: Vec<Hint> = Vec::new();
    for (i, key) in elements.iter().enumerate() {
        let is_final_key = i == elements.len() - 1;
        parent_key.push((*key).to_owned());
        let next_value = if let Some(instance) = node_model(&model) {
            parent_key = vec![(*key).to_owned()];
            parent_key_types = get_key_types(&instance.class, key)?;
            if is_final_key {
                return Ok(());
            }
            let held: Option<&Value> = match &model {
                Node::Held(value) => Some(*value),
                _ => None,
            };
            let field = match held {
                Some(Value::Model(held)) => held
                    .dict
                    .iter()
                    .find(|(name, _)| name == key)
                    .map(|(_, value)| Node::Held(value)),
                _ => instance
                    .dict
                    .iter()
                    .find(|(name, _)| name == key)
                    .map(|(_, value)| Node::Made(Owned::new(value.clone()))),
            };
            let next = match field {
                Some(found) if !matches!(found.value(), Some(Value::None)) => found,
                _ => {
                    let next_type = type_at(&parent_key_types, parent_key.len() - 1)?;
                    Node::Made(Owned::new(
                        initialize_value(&next_type)?.unwrap_or(Value::None),
                    ))
                }
            };
            parent = Some(model);
            next
        } else if let Some(items) = node_list(&model) {
            let index = match parse_index(key) {
                Ok(index) => index,
                Err(error) => {
                    let parent_text = match &parent {
                        Some(parent) => parent.str()?,
                        None => checked_str(instance)?,
                    };
                    return Err(invalid_index(
                        key,
                        path,
                        &parent_text,
                        &parent_key,
                        &model.str()?,
                        &error,
                    ));
                }
            };
            type_at(&parent_key_types, parent_key.len() - 1)?;
            if !index.below_len(items.len()) {
                return Ok(());
            }
            let next = list_item(&model, index.position(items.len())?);
            if is_final_key {
                return Ok(());
            }
            next
        } else if is_dict(&model) {
            type_at(&parent_key_types, parent_key.len() - 1)?;
            if is_final_key {
                return Ok(());
            }
            match dict_item(&model, key) {
                Some(value) => value,
                None => return Ok(()),
            }
        } else {
            return Err(PyError::key(&format!("Key '{key}' not found in model.")));
        };
        model = next_value;
    }
    Ok(())
}

// --------------------------------------------------------------------------------------
// The nested-value mixin: set
// --------------------------------------------------------------------------------------

/// A step from the instance to a value inside it.
#[derive(Debug, Clone)]
enum Step {
    /// A field of a model (`__dict__`).
    Attr(String),
    /// `root` of a `RootModel`.
    Root,
    /// An item of a list.
    Index(usize),
    /// A str key of a dict.
    Key(String),
}

/// One step down from a value, by a step that is no dict key.
fn step_ref<'a>(value: &'a Value, step: &Step) -> Option<&'a Value> {
    match (step, value) {
        (Step::Attr(name), Value::Model(model)) => model
            .dict
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, v)| v),
        (Step::Root, Value::Model(model)) => model
            .dict
            .iter()
            .find(|(key, _)| key == "root")
            .map(|(_, v)| v),
        (Step::Index(index), Value::List(items)) => items.get(*index),
        (Step::Key(key), Value::Dict(dict)) => dict.get(&Value::Str(key.clone())),
        _ => None,
    }
}

fn resolve<'a>(value: &'a Value, steps: &[Step]) -> Option<&'a Value> {
    let mut current = value;
    for step in steps {
        current = step_ref(current, step)?;
    }
    Some(current)
}

/// One step down from a value, by a step that is no dict key, for a change.
fn step_mut<'a>(value: &'a mut Value, step: &Step) -> Option<&'a mut Value> {
    match (step, value) {
        (Step::Attr(name), Value::Model(model)) => model
            .dict
            .iter_mut()
            .find(|(key, _)| key == name)
            .map(|(_, v)| v),
        (Step::Root, Value::Model(model)) => model
            .dict
            .iter_mut()
            .find(|(key, _)| key == "root")
            .map(|(_, v)| v),
        (Step::Index(index), Value::List(items)) => items.get_mut(*index),
        _ => None,
    }
}

/// Follows `steps`, none of them a dict key, for a change.
fn resolve_mut<'a>(value: &'a mut Value, steps: &[Step]) -> Option<&'a mut Value> {
    let mut current = value;
    for step in steps {
        current = step_mut(current, step)?;
    }
    Some(current)
}

/// Runs `f` on the value at `steps`, without recursion.
///
/// `eos-pydantic`'s dict lends no entry mutably: the entries of each dict on the way are
/// taken out of it (the dict is left empty in its place), and the dict is built again from
/// them in their order once `f` is done.
fn with_mut<R>(root: &mut Value, steps: &[Step], f: impl FnOnce(&mut Value) -> R) -> Option<R> {
    // The positions of the dict keys among the steps.
    let keys: Vec<usize> = steps
        .iter()
        .enumerate()
        .filter(|(_, step)| matches!(step, Step::Key(_)))
        .map(|(position, _)| position)
        .collect();
    // For each dict on the way: its entries and the position of the key's entry.
    let mut taken: Vec<(Vec<(Value, Value)>, usize)> = Vec::new();
    let mut lost = false;
    for (n, &position) in keys.iter().enumerate() {
        let from = if n == 0 { 0 } else { keys[n - 1] + 1 };
        let base = match taken.last_mut() {
            None => Some(&mut *root),
            Some((pairs, entry)) => Some(&mut pairs[*entry].1),
        };
        let Some(Value::Dict(dict)) =
            base.and_then(|base| resolve_mut(base, &steps[from..position]))
        else {
            lost = true;
            break;
        };
        let Step::Key(key) = &steps[position] else {
            lost = true;
            break;
        };
        let wanted = Value::Str(key.clone());
        let pairs = std::mem::take(dict).into_pairs();
        match pairs.iter().position(|(k, _)| py_eq(k, &wanted)) {
            Some(entry) => taken.push((pairs, entry)),
            None => {
                *dict = rebuild(pairs);
                lost = true;
                break;
            }
        }
    }
    let mut result = None;
    if !lost {
        let from = keys.last().map_or(0, |last| last + 1);
        let base = match taken.last_mut() {
            None => &mut *root,
            Some((pairs, entry)) => &mut pairs[*entry].1,
        };
        result = resolve_mut(base, &steps[from..]).map(f);
    }
    // Put the dicts back, the innermost first.
    while let Some((pairs, _)) = taken.pop() {
        let n = taken.len();
        let from = if n == 0 { 0 } else { keys[n - 1] + 1 };
        let base = match taken.last_mut() {
            None => &mut *root,
            Some((outer, entry)) => &mut outer[*entry].1,
        };
        if let Some(Value::Dict(dict)) = resolve_mut(base, &steps[from..keys[n]]) {
            *dict = rebuild(pairs);
        }
    }
    result
}

/// A dict of entries in their order.
fn rebuild(pairs: Vec<(Value, Value)>) -> Dict {
    let mut dict = Dict::new();
    for (key, value) in pairs {
        dict.insert(key, value);
    }
    dict
}

/// The walk lost the value it was at: cannot happen, the steps were just resolved.
fn lost() -> PyError {
    PyError::new(
        "RuntimeError",
        "the walk of set_nested_value lost its place",
    )
}

/// `model.__pydantic_validator__.validate_assignment(model, key, value)`: assignment with
/// validation whatever `validate_assignment` of the model's config says, and into a
/// frozen model too (pydantic checks `frozen=True` of the model in `BaseModel.__setattr__`,
/// not in the validator; a frozen field still fails with `frozen_field`).
///
/// `eos-pydantic` validates an assignment only through `setattr`, only with
/// `validate_assignment=True` and refuses it with `frozen=True`; for such a model the
/// assignment runs on the class with `validate_assignment` set and `frozen` unset, and the
/// instance gets its class back afterwards.
fn validate_assignment(target: &mut Value, key: &str, value: Value) -> Result<(), ModelError> {
    let Value::Model(instance) = target else {
        return model::setattr(target, key, value);
    };
    if instance.class.config.validate_assignment && !instance.class.config.frozen {
        return model::setattr(target, key, value);
    }
    let original = Arc::clone(&instance.class);
    instance.class = Arc::new(ModelClass {
        name: original.name.clone(),
        config: Config {
            validate_assignment: true,
            frozen: false,
            ..original.config.clone()
        },
        root: original.root,
        fields: original.fields.clone(),
        field_validators: original.field_validators.clone(),
        model_validators: original.model_validators.clone(),
        computed: original.computed.clone(),
        field_serializers: original.field_serializers.clone(),
        private: original.private.clone(),
    });
    let result = model::setattr(target, key, value);
    if let Value::Model(instance) = target {
        instance.class = original;
    }
    result
}

fn unable(
    key: &str,
    path: &str,
    next_type: &Hint,
    parent_key: &[String],
    types: &[Hint],
) -> PyError {
    PyError::type_error(format!(
        "Unable to initialize missing value for key '{key}' in path '{path}' with type {} of \
         {}:{}.",
        next_type.repr(),
        keys_repr(parent_key),
        hints_repr(types)
    ))
}

/// The check of `_set_nested_value` before it writes into a list or dict.
fn check_type(next_type: &Hint, key: &str, path: &str, value: &Value) -> PyResult<()> {
    if next_type.is_class() && !next_type.is_instance(value)? {
        return Err(PyError::type_error(format!(
            "Expected type {} for key '{key}' in path '{path}', but got {}: {}",
            next_type.repr(),
            type_repr(value),
            checked_str(value)?
        )));
    }
    Ok(())
}

/// The bound [`DEPTH_LIMIT`] on `value` at the end of a path of `segments` keys, checked
/// once, before the walk of `_set_nested_value` changes anything (an attribute, a list or a
/// dict it fills in on the way): the value the port refuses leaves the instance as it was.
/// Each key goes one level down, so this is the bound the last step checks again.
fn before_change(checked: &mut bool, value: &Value, segments: usize) -> PyResult<()> {
    if !*checked {
        check_depth(value, segments)?;
        *checked = true;
    }
    Ok(())
}

/// `PydanticModelNestedValueMixin._set_nested_value(path, value)`.
fn set_core(root: &mut Value, path: &str, value: &Value) -> PyResult<()> {
    let elements = segments(path);
    let mut checked = false;
    let mut steps: Vec<Step> = Vec::new();
    let mut parent_steps: Vec<Step> = Vec::new();
    let mut parent_key: Vec<String> = Vec::new();
    let mut parent_key_types: Vec<Hint> = Vec::new();
    for (i, key) in elements.iter().enumerate() {
        let key: &str = key;
        let is_final_key = i == elements.len() - 1;
        parent_key.push(key.to_owned());
        let model = resolve(root, &steps).ok_or_else(lost)?;
        match model {
            Value::Model(instance) if instance.class.root => {
                if is_final_key {
                    let cause = PyError::attribute(format!(
                        "{} object has no attribute 'validate_and_set'",
                        pystr::repr(&instance.class.name)
                    ));
                    return Err(
                        PyError::value(format!("Error updating model: {cause}")).from_cause(cause)
                    );
                }
                steps.push(Step::Root);
            }
            Value::Model(instance) => {
                parent_steps.clone_from(&steps);
                parent_key = vec![key.to_owned()];
                parent_key_types = get_key_types(&instance.class, key)?;
                if is_final_key {
                    check_depth(value, steps.len() + 1)?;
                    let result = with_mut(root, &steps, |target| {
                        validate_assignment(target, key, value.clone())
                    })
                    .ok_or_else(lost)?;
                    return match result {
                        Ok(()) => Ok(()),
                        Err(ModelError::Validation(error)) => {
                            let cause = PyError::new("ValidationError", error.to_string());
                            Err(PyError::value(format!("Error updating model: {cause}"))
                                .from_cause(cause))
                        }
                        Err(ModelError::Raised(error)) => Err(PyError::from(&error)),
                    };
                }
                let missing = !matches!(
                    instance.dict.iter().find(|(name, _)| name == key),
                    Some((_, current)) if !matches!(current, Value::None)
                );
                if missing {
                    let next_type = type_at(&parent_key_types, parent_key.len() - 1)?;
                    let Some(next_value) = initialize_value(&next_type)? else {
                        return Err(unable(
                            key,
                            path,
                            &next_type,
                            &parent_key,
                            &parent_key_types,
                        ));
                    };
                    before_change(&mut checked, value, elements.len())?;
                    with_mut(root, &parent_steps, |parent| {
                        model::setattr(parent, key, next_value)
                    })
                    .ok_or_else(lost)??;
                }
                steps.push(Step::Attr(key.to_owned()));
            }
            Value::List(items) => {
                let len = items.len();
                let index = match parse_index(key) {
                    Ok(index) => index,
                    Err(error) => {
                        let parent = resolve(root, &parent_steps).ok_or_else(lost)?;
                        let model = resolve(root, &steps).ok_or_else(lost)?;
                        return Err(invalid_index(
                            key,
                            path,
                            &checked_str(parent)?,
                            &parent_key,
                            &checked_str(model)?,
                            &error,
                        ));
                    }
                };
                let next_type = type_at(&parent_key_types, parent_key.len() - 1)?;
                let position = if index.below_len(len) {
                    index.position(len)?
                } else {
                    // The first item is initialized before the count is checked: Python
                    // raises its error before it appends anything.
                    let initialize = || match initialize_value(&next_type)? {
                        Some(next_value) => Ok(next_value),
                        None => Err(unable(
                            key,
                            path,
                            &next_type,
                            &parent_key,
                            &parent_key_types,
                        )),
                    };
                    let mut first = Some(initialize()?);
                    let target = extension_target(items, &index).ok_or_else(|| {
                        PyError::new(
                            "MemoryError",
                            format!(
                                "set_nested_value would append more than {LIST_EXTENSION_LIMIT} \
                                 items to a list"
                            ),
                        )
                    })?;
                    before_change(&mut checked, value, elements.len())?;
                    for _ in len..=target {
                        let next_value = match first.take() {
                            Some(next_value) => next_value,
                            None => initialize()?,
                        };
                        with_mut(root, &steps, |list| {
                            if let Value::List(items) = list {
                                items.push(next_value);
                            }
                        })
                        .ok_or_else(lost)?;
                    }
                    target
                };
                if is_final_key {
                    check_type(&next_type, key, path, value)?;
                    check_depth(value, steps.len() + 1)?;
                    with_mut(root, &steps, |list| {
                        if let Value::List(items) = list {
                            items[position] = value.clone();
                        }
                    })
                    .ok_or_else(lost)?;
                    return Ok(());
                }
                steps.push(Step::Index(position));
            }
            Value::Dict(dict) => {
                let next_type = type_at(&parent_key_types, parent_key.len() - 1)?;
                let wanted = Value::Str(key.to_owned());
                if is_final_key {
                    check_type(&next_type, key, path, value)?;
                    check_depth(value, steps.len() + 1)?;
                    with_mut(root, &steps, |target| {
                        if let Value::Dict(dict) = target {
                            dict.insert(wanted, value.clone());
                        }
                    })
                    .ok_or_else(lost)?;
                    return Ok(());
                }
                if dict.get(&wanted).is_none() {
                    let Some(next_value) = initialize_value(&next_type)? else {
                        return Err(unable(
                            key,
                            path,
                            &next_type,
                            &parent_key,
                            &parent_key_types,
                        ));
                    };
                    before_change(&mut checked, value, elements.len())?;
                    with_mut(root, &steps, |target| {
                        if let Value::Dict(dict) = target {
                            dict.insert(wanted, next_value);
                        }
                    })
                    .ok_or_else(lost)?;
                }
                steps.push(Step::Key(key.to_owned()));
            }
            _ => return Err(PyError::key(&format!("Key '{key}' not found in model."))),
        }
    }
    Ok(())
}

/// The key of the registry of callbacks in the private state.
const CALLBACKS: &str = "nested_value_callbacks";

/// `PydanticModelNestedValueMixin.set_nested_value(path, value)`: `_set_nested_value`,
/// then the callbacks registered for the path or a parent of it, each function once per
/// registered path, in the order of registration.
///
/// The callbacks receive the instance after the change, the stripped path, the old value
/// (`None` if `get_nested_value` raised) and `value` as given (not as validated). The store
/// sees the change: the instance stays the owner of its entries (see [`PrivateStore`]).
///
/// # Errors
///
/// The errors of the walk (`KeyError`, `IndexError`, `TypeError`, `ValueError` of a
/// failed validation with the `ValidationError` as cause), raised after the changes made
/// before them; the `TypeError` of a model without a hash, raised after the change; the
/// errors of the callbacks; `RecursionError`, before any change, of an instance deeper
/// than [`DEPTH_LIMIT`] or of a value that would be deeper than it at its place.
pub fn set_nested_value(
    instance: &mut Value,
    store: &mut PrivateStore,
    path: &str,
    value: &Value,
) -> PyResult<()> {
    check_depth(instance, 0)?;
    let path = path.trim_matches('/');
    // Python reads the old value on every call (a computed field on the path runs, its
    // errors are swallowed); it is copied only for callbacks that may be called.
    let old_value = Owned::new(if store.may_call_back(instance) {
        get_nested_value(instance, path).unwrap_or(Value::None)
    } else {
        drop(walk(instance, path));
        Value::None
    });
    let before = identity(instance);
    let changed = set_core(instance, path, value);
    store.moved(before, identity(instance));
    let refreshed = store.refresh(instance);
    changed?;
    refreshed?;
    let registry = store.get(instance, CALLBACKS, Value::Dict(Dict::new()))?;
    let Value::Dict(registry) = registry else {
        return Err(PyError::attribute(format!(
            "'{}' object has no attribute 'items'",
            registry.type_name()
        )));
    };
    let mut triggered: Vec<(String, usize)> = Vec::new();
    for (cb_path, callbacks) in registry.iter() {
        let Some(cb_path) = cb_path.as_str_like() else {
            return Err(PyError::type_error(format!(
                "unsupported operand type(s) for +: '{}' and 'str'",
                cb_path.type_name()
            )));
        };
        if path != cb_path && !path.starts_with(&format!("{cb_path}/")) {
            continue;
        }
        let Value::List(callbacks) = callbacks else {
            return Err(PyError::type_error(format!(
                "'{}' object is not iterable",
                callbacks.type_name()
            )));
        };
        for callback in callbacks {
            let id = function_id(callback);
            if let Some(id) = id
                && triggered.iter().any(|(p, i)| p == cb_path && *i == id)
            {
                continue;
            }
            call(callback, instance, path, old_value.get(), value)?;
            if let Some(id) = id {
                triggered.push((cb_path.to_owned(), id));
            }
        }
    }
    Ok(())
}

/// `PydanticModelNestedValueMixin.track_nested_value(path, callback)`: registers the
/// callback for the path stripped of slashes, after the path passed
/// [`validate_path_structure`].
///
/// # Errors
///
/// `ValueError("Path '...' is invalid: ...")` of a path that does not pass; the
/// `TypeError` of a model without a hash.
pub fn track_nested_value(
    instance: &Value,
    store: &mut PrivateStore,
    path: &str,
    callback: &Value,
) -> PyResult<()> {
    if let Err(error) = validate_path_structure(instance, path) {
        if error.class == "Unported" {
            return Err(error);
        }
        return Err(PyError::value(format!("Path '{path}' is invalid: {error}")));
    }
    let path = path.trim_matches('/');
    let registry = store.get(instance, CALLBACKS, Value::Dict(Dict::new()))?;
    let Value::Dict(mut registry) = registry else {
        return Err(PyError::unported(
            "a registry of callbacks that is no dict is not ported",
        ));
    };
    let key = Value::Str(path.to_owned());
    let mut callbacks = match registry.get(&key) {
        None => Vec::new(),
        Some(Value::List(callbacks)) => callbacks.clone(),
        Some(other) => {
            return Err(PyError::attribute(format!(
                "'{}' object has no attribute 'append'",
                other.type_name()
            )));
        }
    };
    callbacks.push(callback.clone());
    registry.insert(key, Value::List(callbacks));
    store.set(instance, CALLBACKS, Value::Dict(registry))
}

// --------------------------------------------------------------------------------------
// PydanticBaseModel
// --------------------------------------------------------------------------------------

/// `PydanticBaseModel.model_config`: `arbitrary_types_allowed`, `use_enum_values` and
/// `validate_assignment`. A subclass that sets its own `model_config` gets these merged
/// in by pydantic; with `eos-pydantic`, start from this config (`..pydantic_base_config()`).
#[must_use]
pub fn pydantic_base_config() -> Config {
    Config {
        arbitrary_types_allowed: true,
        use_enum_values: true,
        validate_assignment: true,
        ..Config::default()
    }
}

/// A random 64-bit number of the standard library's hasher keys (not cryptographic).
fn random_u64() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    hasher.finish()
}

/// `str(uuid.uuid4())`: a random UUID of version 4 in lower case. Python takes its bits
/// from `os.urandom`; the port from the standard library's random hasher keys.
#[must_use]
pub fn uuid4() -> String {
    let mut bytes = [0_u8; 16];
    bytes[..8].copy_from_slice(&random_u64().to_le_bytes());
    bytes[8..].copy_from_slice(&random_u64().to_le_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x40;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// `class <name>(PydanticBaseModel):` — the builder every model of EOS starts from: the
/// config of [`pydantic_base_config`] and the private `_uuid` with its factory.
#[must_use]
pub fn pydantic_base_model(name: &str) -> ModelBuilder {
    ModelBuilder::new(name)
        .config(pydantic_base_config())
        .private_attr("_uuid", || Value::Str(uuid4()))
}

/// `PydanticBaseModel.reset_to_defaults()`: assigns every field its default (the factory
/// called, `PydanticUndefined` for a required field), skipping the assignments that raise
/// `AttributeError`, `TypeError` or `ValidationError`.
///
/// # Errors
///
/// Any other exception of an assignment (a `KeyError` of a validator), after the fields
/// before it were reset; `RecursionError` of an instance deeper than [`DEPTH_LIMIT`].
pub fn reset_to_defaults(instance: &mut Value) -> PyResult<()> {
    check_depth(instance, 0)?;
    let Value::Model(model) = &*instance else {
        return Err(PyError::type_error(
            "reset_to_defaults of a value that is no model",
        ));
    };
    let fields: Vec<ModelField> = model.class.fields.clone();
    for field in &fields {
        let default = match &field.field.default {
            FieldDefault::Factory(factory, _) => factory(),
            FieldDefault::Value(value) => value.clone(),
            FieldDefault::Required => undefined(),
        };
        match model::setattr(instance, &field.name, default) {
            Ok(()) | Err(ModelError::Validation(_)) => {}
            Err(ModelError::Raised(error))
                if error.class == "AttributeError" || error.class == "TypeError" => {}
            Err(ModelError::Raised(error)) => return Err(PyError::from(&error)),
        }
    }
    Ok(())
}

/// The arguments of the overridden `model_dump`: pydantic's keywords and the two of the
/// override.
#[derive(Debug, Clone)]
pub struct DumpArgs {
    /// `mode="json"`.
    pub json_mode: bool,
    /// The other keywords of pydantic.
    pub options: DumpOptions,
    /// `include_computed_fields` (true by default).
    pub include_computed_fields: bool,
    /// `exclude_computed_fields`, which wins over `include_computed_fields` if given.
    pub exclude_computed_fields: Option<bool>,
}

impl Default for DumpArgs {
    fn default() -> Self {
        Self {
            json_mode: false,
            options: DumpOptions::default(),
            include_computed_fields: true,
            exclude_computed_fields: None,
        }
    }
}

/// `PydanticBaseModel.model_dump(...)`: the computed fields included unless
/// `include_computed_fields=False` or `exclude_computed_fields=True`.
///
/// `eos-pydantic` has no `exclude_computed_fields`; its `round_trip`, which only leaves
/// out the computed fields there, stands in for it.
///
/// # Errors
///
/// The `PydanticSerializationError` and `ValueError` of pydantic's dump; `RecursionError`
/// of an instance deeper than [`DEPTH_LIMIT`].
pub fn model_dump(instance: &Value, args: &DumpArgs) -> PyResult<Value> {
    check_depth(instance, 0)?;
    let exclude = args
        .exclude_computed_fields
        .unwrap_or(!args.include_computed_fields);
    let mut options = args.options.clone();
    if exclude {
        options.round_trip = true;
    }
    let dumped = if args.json_mode {
        serialize::model_dump_json_mode(instance, &options)
    } else {
        serialize::model_dump(instance, &options)
    };
    Ok(dumped?)
}

/// `PydanticBaseModel.model_dump_json(indent=indent, ...)`: `json.dumps(model_dump(...),
/// indent=indent, default=str)`.
///
/// # Errors
///
/// The errors of [`model_dump`] and of [`pyjson::dumps`].
pub fn model_dump_json(
    instance: &Value,
    args: &DumpArgs,
    indent: Option<pyjson::Indent>,
) -> PyResult<String> {
    let data = model_dump(instance, args)?;
    let options = pyjson::DumpsOptions {
        indent,
        default: pyjson::JsonDefault::Str,
        ..pyjson::DumpsOptions::default()
    };
    pyjson::dumps(&data, &options)
}

/// `PydanticBaseModel.to_dict()`: `model_dump()`.
///
/// # Errors
///
/// The errors of [`model_dump`].
pub fn to_dict(instance: &Value) -> PyResult<Value> {
    model_dump(instance, &DumpArgs::default())
}

/// `PydanticBaseModel.to_json()`: `model_dump_json()`.
///
/// # Errors
///
/// The errors of [`model_dump_json`].
pub fn to_json(instance: &Value) -> PyResult<String> {
    model_dump_json(instance, &DumpArgs::default(), None)
}

/// `Model.from_dict(data)`: `model_validate(data)`.
///
/// # Errors
///
/// The `ValidationError` of the validation (and what a validator raises); the
/// `RecursionError` of data deeper than [`DEPTH_LIMIT`] as [`ModelError::Raised`].
pub fn from_dict(class: &Arc<ModelClass>, data: &Value) -> Result<Value, ModelError> {
    if let Err(error) = check_depth(data, 1) {
        return Err(ModelError::Raised(PyErrorValue {
            class: error.class.to_owned(),
            message: error.message,
        }));
    }
    model::model_validate(class, data, None)
}

/// The error of [`from_json`]: Python's JSON reader or the validation.
#[derive(Debug)]
pub enum FromJsonError {
    /// `json.loads` raised.
    Json(PyError),
    /// `model_validate` raised.
    Model(ModelError),
}

/// `Model.from_json(json_str)`: `model_validate(json.loads(json_str))`, the validation of
/// Python values (not pydantic's JSON validation).
///
/// # Errors
///
/// The errors of [`pyjson::loads`] and of the validation.
pub fn from_json(class: &Arc<ModelClass>, json_str: &str) -> Result<Value, FromJsonError> {
    let data = pyjson::loads(json_str).map_err(FromJsonError::Json)?;
    from_dict(class, &data).map_err(FromJsonError::Model)
}

/// A field or a computed field, as `model_fields[name]` or `model_computed_fields[name]`.
#[derive(Clone, Copy)]
pub enum FieldInfo<'a> {
    /// A field.
    Field(&'a ModelField),
    /// A computed field.
    Computed(&'a ComputedField),
}

/// `model_fields.get(name) or model_computed_fields.get(name)`.
#[must_use]
pub fn field_info<'a>(class: &'a ModelClass, name: &str) -> Option<FieldInfo<'a>> {
    class.field(name).map(FieldInfo::Field).or_else(|| {
        class
            .computed
            .iter()
            .find(|c| c.name == name)
            .map(FieldInfo::Computed)
    })
}

/// `PydanticBaseModel._field_extra_dict(model_field)`: `json_schema_extra` if it is a
/// dict, else `{}` (also for `None`).
#[must_use]
pub fn field_extra_dict(model_field: Option<FieldInfo<'_>>) -> Dict {
    let extra = match model_field {
        None => None,
        Some(FieldInfo::Field(field)) => field.field.json_schema_extra.as_ref(),
        Some(FieldInfo::Computed(computed)) => computed.json_schema_extra.as_ref(),
    };
    match extra {
        Some(Value::Dict(dict)) => dict.clone(),
        _ => Dict::new(),
    }
}

/// `PydanticBaseModel.field_description(field_name)`: of a field
/// `json_schema_extra["description"]` or the description; of a computed field the
/// description (pydantic's, from the docstring if none is given),
/// `json_schema_extra["description"]` or `"-"`; `None` for no field.
#[must_use]
pub fn field_description(class: &ModelClass, field_name: &str) -> Option<String> {
    let description = Value::Str("description".to_owned());
    if let Some(field) = class.field(field_name) {
        let extra = field_extra_dict(Some(FieldInfo::Field(field)));
        if let Some(value) = extra.get(&description) {
            return Some(value.str());
        }
        return field.field.description.clone().filter(|d| !d.is_empty());
    }
    let computed = class.computed.iter().find(|c| c.name == field_name)?;
    if let Some(text) = computed.description.as_ref().filter(|d| !d.is_empty()) {
        return Some(text.clone());
    }
    let extra = field_extra_dict(Some(FieldInfo::Computed(computed)));
    if let Some(value) = extra.get(&description) {
        return Some(value.str());
    }
    Some("-".to_owned())
}

/// `PydanticBaseModel.field_deprecated(field_name)`: `str(json_schema_extra["deprecated"])`
/// of a field, else `None`.
#[must_use]
pub fn field_deprecated(class: &ModelClass, field_name: &str) -> Option<String> {
    let field = class.field(field_name)?;
    field_extra_dict(Some(FieldInfo::Field(field)))
        .get(&Value::Str("deprecated".to_owned()))
        .map(Value::str)
}

/// `PydanticBaseModel.field_examples(field_name)`: `json_schema_extra["examples"]` of a
/// field, else `None`.
#[must_use]
pub fn field_examples(class: &ModelClass, field_name: &str) -> Option<Value> {
    let field = class.field(field_name)?;
    field_extra_dict(Some(FieldInfo::Field(field)))
        .get(&Value::Str("examples".to_owned()))
        .cloned()
}

#[cfg(test)]
mod tests {
    use eos_pydantic::value::Value;

    use super::{Index, extension_allowed, extension_target};

    /// The bound on the items `_set_nested_value` appends, as numbers (no list of that
    /// size is built): `target - len + 1` items, at most 1,048,576.
    #[test]
    fn a_list_extends_by_at_most_1_048_576_items() {
        assert!(extension_allowed(0, 1_048_575));
        assert!(!extension_allowed(0, 1_048_576));
        // From a list that is not empty the count, not the index, is bounded.
        assert!(extension_allowed(10, 1_048_585));
        assert!(!extension_allowed(10, 1_048_586));
        assert!(extension_allowed(2_000_000, 2_000_000));
    }

    /// The decision `_set_nested_value` takes on a list it extends, with the length of the
    /// list itself: from ten items it appends up to index 1,048,585.
    #[test]
    fn a_list_that_is_not_empty_extends_from_its_end() {
        let ten = vec![Value::None; 10];
        assert_eq!(
            extension_target(&ten, &Index::Small(1_048_585)),
            Some(1_048_585)
        );
        assert_eq!(extension_target(&ten, &Index::Small(1_048_586)), None);
        assert_eq!(extension_target(&ten, &Index::Small(10)), Some(10));
        assert_eq!(
            extension_target(&[], &Index::Small(1_048_575)),
            Some(1_048_575)
        );
        assert_eq!(extension_target(&[], &Index::Small(1_048_576)), None);
        assert_eq!(extension_target(&ten, &Index::HugePositive), None);
    }
}
