//! Walks over values whose depth the input sets (a JSON document, a variable name with many
//! nested delimiters, a model given as init value): copy, comparison, drop, the deep update
//! and the descent along a path of keys, each with a stack of its own on the heap instead of
//! recursion, so that a deep value needs no more of the thread's stack than a flat one.
//! Lists, tuples, sets, dicts and model instances (their fields, extra and private values)
//! are walked level by level.
//!
//! `Clone`, `Drop` and [`py_eq`] of [`Value`] recurse once per level, and so do Python's
//! `deep_update`, `_merge_settings` and `_keep_out_of_config_file`. Python raises
//! `RecursionError` past its recursion limit; these return the result at any depth (see
//! `rust/PORTING.md`).
//!
//! A value the crate hands out whose depth the input sets comes in a [`Deep`], which drops
//! it with [`drop_value`]; the recursive `Drop` of a `Value` ends the process with a stack
//! overflow at about 30,000 levels of dicts on a thread of 2 MiB.

use std::sync::Arc;

use eos_pydantic::value::{Dict, ModelInstance, Value, py_eq};

/// A value that [`Deep`] can hold: dropped level by level, copied level by level.
pub trait Dispose: Sized {
    /// Drops the value container by container ([`drop_value`]).
    fn dispose(self);
    /// A copy made level by level ([`clone`]).
    #[must_use]
    fn copy(&self) -> Self;
    /// The empty value that takes the place of one handed out.
    #[must_use]
    fn empty() -> Self;
}

impl Dispose for Value {
    fn dispose(self) {
        drop_value(self);
    }
    fn copy(&self) -> Self {
        clone(self)
    }
    fn empty() -> Self {
        Value::None
    }
}

impl Dispose for Dict {
    fn dispose(self) {
        drop_dict(self);
    }
    fn copy(&self) -> Self {
        clone_dict(self)
    }
    fn empty() -> Self {
        Dict::new()
    }
}

/// A value whose depth the input sets, dropped with [`drop_value`] instead of the recursive
/// `Drop` of [`Value`], and copied with [`clone`]. It derefs to the value; [`Deep::into_inner`]
/// hands the value out, which the caller then drops with [`drop_value`] where it may be deep.
pub struct Deep<T: Dispose>(T);

impl<T: Dispose> Deep<T> {
    /// Holds `value`.
    #[must_use]
    pub fn new(value: T) -> Self {
        Self(value)
    }

    /// The value, for the caller to drop with [`drop_value`].
    #[must_use]
    pub fn into_inner(mut self) -> T {
        std::mem::replace(&mut self.0, T::empty())
    }
}

impl<T: Dispose> Drop for Deep<T> {
    fn drop(&mut self) {
        std::mem::replace(&mut self.0, T::empty()).dispose();
    }
}

impl<T: Dispose> std::ops::Deref for Deep<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: Dispose> std::ops::DerefMut for Deep<T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: Dispose> Clone for Deep<T> {
    fn clone(&self) -> Self {
        Self(self.0.copy())
    }
}

impl<T: Dispose> Default for Deep<T> {
    fn default() -> Self {
        Self(T::empty())
    }
}

impl<T: Dispose + std::fmt::Debug> std::fmt::Debug for Deep<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl<T: Dispose> From<T> for Deep<T> {
    fn from(value: T) -> Self {
        Self(value)
    }
}

/// The kind of a container of items.
#[derive(Clone, Copy)]
enum Kind {
    List,
    Tuple,
    Set,
    FrozenSet,
}

impl Kind {
    fn wrap(self, items: Vec<Value>) -> Value {
        match self {
            Self::List => Value::List(items),
            Self::Tuple => Value::Tuple(items),
            Self::Set => Value::Set(items),
            Self::FrozenSet => Value::FrozenSet(items),
        }
    }
}

/// A container being rebuilt: the items of the original and the rebuilt ones so far.
enum Frame<'a> {
    Items {
        kind: Kind,
        items: &'a [Value],
        built: Vec<Value>,
    },
    Pairs {
        pairs: Vec<(&'a Value, &'a Value)>,
        built: Vec<(Value, Value)>,
    },
    /// A model instance: the values of its fields, extra and private attributes in that
    /// order.
    Model {
        instance: &'a ModelInstance,
        values: Vec<&'a Value>,
        built: Vec<Value>,
    },
}

impl<'a> Frame<'a> {
    /// The frame of a container that `enter` admits at `level`, `None` for a leaf.
    fn open(
        value: &'a Value,
        level: usize,
        enter: &mut impl FnMut(&Value, usize) -> bool,
    ) -> Option<Self> {
        let items = |kind: Kind, items: &'a [Value]| Frame::Items {
            kind,
            items,
            built: Vec::with_capacity(items.len()),
        };
        if !enter(value, level) {
            return None;
        }
        Some(match value {
            Value::List(list) => items(Kind::List, list),
            Value::Tuple(tuple) => items(Kind::Tuple, tuple),
            Value::Set(set) => items(Kind::Set, set),
            Value::FrozenSet(set) => items(Kind::FrozenSet, set),
            Value::Dict(dict) => Frame::Pairs {
                pairs: dict.iter().collect(),
                built: Vec::with_capacity(dict.len()),
            },
            Value::Model(instance) => {
                let values: Vec<&Value> = attributes(instance).map(|(_, v)| v).collect();
                Frame::Model {
                    instance,
                    built: Vec::with_capacity(values.len()),
                    values,
                }
            }
            _ => return None,
        })
    }

    /// Takes the rebuilt value of the child last handed out.
    fn accept(&mut self, value: Value) {
        match self {
            Frame::Items { built, .. } | Frame::Model { built, .. } => built.push(value),
            Frame::Pairs { built, .. } => {
                if let Some(entry) = built.last_mut() {
                    entry.1 = value;
                }
            }
        }
    }

    /// The next child to rebuild, after its key (mapped by `leaf` at `level`); `None` when
    /// all children are done.
    fn next<E>(
        &mut self,
        level: usize,
        leaf: &mut impl FnMut(&Value, usize) -> Result<Value, E>,
    ) -> Result<Option<&'a Value>, E> {
        match self {
            Frame::Items { items, built, .. } => Ok(items.get(built.len())),
            Frame::Model { values, built, .. } => Ok(values.get(built.len()).copied()),
            Frame::Pairs { pairs, built } => match pairs.get(built.len()) {
                Some(&(key, value)) => {
                    built.push((leaf(key, level)?, Value::None));
                    Ok(Some(value))
                }
                None => Ok(None),
            },
        }
    }

    fn finish(self) -> Value {
        match self {
            Frame::Items { kind, built, .. } => kind.wrap(built),
            Frame::Pairs { built, .. } => Value::Dict(dict_of(built)),
            Frame::Model {
                instance, built, ..
            } => {
                let mut built = built.into_iter();
                let mut names = |pairs: &[(String, Value)]| -> Vec<(String, Value)> {
                    pairs
                        .iter()
                        .map(|(name, _)| (name.clone(), built.next().unwrap_or(Value::None)))
                        .collect()
                };
                let dict = names(&instance.dict);
                let extra = instance.extra.as_deref().map(&mut names);
                let private = instance.private.as_deref().map(&mut names);
                Value::Model(Box::new(ModelInstance {
                    class: Arc::clone(&instance.class),
                    dict,
                    fields_set: instance.fields_set.clone(),
                    extra,
                    private,
                }))
            }
        }
    }

    /// Drops what the frame has rebuilt, level by level.
    fn abandon(self) {
        match self {
            Frame::Items { built, .. } | Frame::Model { built, .. } => {
                drop_value(Value::List(built));
            }
            Frame::Pairs { built, .. } => drop_dict(dict_of(built)),
        }
    }
}

/// The attributes of a model instance: its fields (`__dict__`), extra and private values.
fn attributes(instance: &ModelInstance) -> impl Iterator<Item = &(String, Value)> {
    let extra = instance.extra.iter().flatten();
    let private = instance.private.iter().flatten();
    instance.dict.iter().chain(extra).chain(private)
}

/// Rebuilds `value`: the containers that `enter` admits (given the value and its level, the
/// root at 0) with their items rebuilt in order, every other value and every key mapped by
/// `leaf`. The first error of `leaf` in that order ends the walk.
///
/// # Errors
///
/// The first error of `leaf`.
pub(crate) fn rebuild<E>(
    value: &Value,
    mut enter: impl FnMut(&Value, usize) -> bool,
    mut leaf: impl FnMut(&Value, usize) -> Result<Value, E>,
) -> Result<Value, E> {
    match Frame::open(value, 0, &mut enter) {
        Some(root) => run(root, enter, leaf),
        None => leaf(value, 0),
    }
}

/// [`rebuild`] of a dict, always entered.
///
/// # Errors
///
/// The first error of `leaf`.
pub(crate) fn rebuild_dict<E>(
    dict: &Dict,
    enter: impl FnMut(&Value, usize) -> bool,
    leaf: impl FnMut(&Value, usize) -> Result<Value, E>,
) -> Result<Dict, E> {
    let root = Frame::Pairs {
        pairs: dict.iter().collect(),
        built: Vec::with_capacity(dict.len()),
    };
    Ok(match run(root, enter, leaf)? {
        Value::Dict(rebuilt) => rebuilt,
        _ => Dict::new(),
    })
}

fn run<E>(
    root: Frame<'_>,
    enter: impl FnMut(&Value, usize) -> bool,
    leaf: impl FnMut(&Value, usize) -> Result<Value, E>,
) -> Result<Value, E> {
    let mut stack = vec![root];
    let result = walk(&mut stack, enter, leaf);
    // What an error leaves rebuilt.
    for frame in stack {
        frame.abandon();
    }
    result
}

fn walk<'a, E>(
    stack: &mut Vec<Frame<'a>>,
    mut enter: impl FnMut(&Value, usize) -> bool,
    mut leaf: impl FnMut(&Value, usize) -> Result<Value, E>,
) -> Result<Value, E> {
    let mut done: Option<Value> = None;
    loop {
        let level = stack.len();
        let child = match stack.last_mut() {
            Some(frame) => {
                if let Some(value) = done.take() {
                    frame.accept(value);
                }
                frame.next(level, &mut leaf)?
            }
            None => return Ok(done.unwrap_or(Value::None)),
        };
        match child {
            Some(child) => match Frame::open(child, level, &mut enter) {
                Some(frame) => stack.push(frame),
                None => done = Some(leaf(child, level)?),
            },
            None => done = stack.pop().map(Frame::finish),
        }
    }
}

/// A dict of entries whose keys are unique, in their order.
pub(crate) fn dict_of(pairs: Vec<(Value, Value)>) -> Dict {
    let mut dict = Dict::new();
    for (key, value) in pairs {
        dict.insert(key, value);
    }
    dict
}

/// A copy of `value`: lists, tuples, sets, dicts and model instances copied level by level,
/// any other value by its `Clone`. Where Python shares a value between two places, the port
/// holds a copy.
#[must_use]
pub fn clone(value: &Value) -> Value {
    match rebuild(
        value,
        |_, _| true,
        |leaf, _| Ok::<_, std::convert::Infallible>(leaf.clone()),
    ) {
        Ok(copy) => copy,
        Err(never) => match never {},
    }
}

/// [`clone`] of a dict.
#[must_use]
pub fn clone_dict(dict: &Dict) -> Dict {
    match rebuild_dict(
        dict,
        |_, _| true,
        |leaf, _| Ok::<_, std::convert::Infallible>(leaf.clone()),
    ) {
        Ok(copy) => copy,
        Err(never) => match never {},
    }
}

/// `dict[key] = value`: an equal key keeps its place and its key object; the value it
/// replaces and the key given are dropped level by level.
pub fn insert(dict: &mut Dict, key: Value, value: Value) {
    if dict.get(&key).is_none() {
        dict.insert(key, value);
        return;
    }
    let mut pairs = std::mem::take(dict).into_pairs();
    match pairs.iter_mut().find(|(existing, _)| py_eq(existing, &key)) {
        Some(entry) => {
            drop_value(std::mem::replace(&mut entry.1, value));
            drop_value(key);
        }
        None => pairs.push((key, value)),
    }
    *dict = dict_of(pairs);
}

/// Drops `value` container by container: lists, tuples, sets, dicts and model instances.
pub fn drop_value(value: Value) {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
            Value::Model(mut instance) => {
                let extra = instance.extra.take().into_iter().flatten();
                let private = instance.private.take().into_iter().flatten();
                let dict = std::mem::take(&mut instance.dict);
                pending.extend(dict.into_iter().chain(extra).chain(private).map(|(_, v)| v));
            }
            Value::List(items)
            | Value::Tuple(items)
            | Value::Set(items)
            | Value::FrozenSet(items) => {
                pending.extend(items);
            }
            Value::Dict(dict) => {
                for (key, item) in dict.into_pairs() {
                    pending.push(key);
                    pending.push(item);
                }
            }
            other => drop(other),
        }
    }
}

/// [`drop_value`] of a dict.
pub fn drop_dict(dict: Dict) {
    drop_value(Value::Dict(dict));
}

/// `a == b` of Python, as [`py_eq`] has it: lists, tuples and dicts compared level by level,
/// every other pair by [`py_eq`].
#[must_use]
pub fn eq(a: &Value, b: &Value) -> bool {
    let mut pending = vec![(a, b)];
    while let Some((a, b)) = pending.pop() {
        match (a, b) {
            (Value::List(x), Value::List(y)) | (Value::Tuple(x), Value::Tuple(y)) => {
                if x.len() != y.len() {
                    return false;
                }
                pending.extend(x.iter().zip(y));
            }
            (Value::Dict(x), Value::Dict(y)) => {
                if x.len() != y.len() {
                    return false;
                }
                for (key, value) in x.iter() {
                    match y.get(key) {
                        Some(other) => pending.push((value, other)),
                        None => return false,
                    }
                }
            }
            _ => {
                if !py_eq(a, b) {
                    return false;
                }
            }
        }
    }
    true
}

/// What [`update`] does with a key that both dicts hold.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Update {
    /// `deep_update` of pydantic: two dicts merge, anything else is replaced.
    Deep,
    /// `_merge_settings` of `config.py`: two dicts merge, a dict over a model stops the
    /// merge, anything else is replaced.
    Settings,
}

/// A dict over a model in [`update`] with [`Update::Settings`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct DictOverModel;

/// A dict being updated: its entries, the rest of its update and its place in the parent.
struct UpdateFrame {
    entries: Vec<(Value, Value)>,
    update: std::vec::IntoIter<(Value, Value)>,
    slot: usize,
}

/// `mapping` updated by `update` in the order of the update: a key `mapping` holds keeps
/// its place and its key object, a new key goes to the end, and where both values are
/// dicts they merge the same way.
///
/// # Errors
///
/// [`DictOverModel`] with [`Update::Settings`] for a dict in the update over a model, the
/// first in that order.
pub(crate) fn update(mapping: Dict, update: Dict, mode: Update) -> Result<Dict, DictOverModel> {
    let mut stack = vec![UpdateFrame {
        entries: mapping.into_pairs(),
        update: update.into_pairs().into_iter(),
        slot: 0,
    }];
    loop {
        let Some(top) = stack.last_mut() else {
            return Ok(Dict::new());
        };
        let Some((key, value)) = top.update.next() else {
            let Some(done) = stack.pop() else {
                return Ok(Dict::new());
            };
            let dict = dict_of(done.entries);
            match stack.last_mut() {
                Some(parent) => {
                    if let Some(entry) = parent.entries.get_mut(done.slot) {
                        entry.1 = Value::Dict(dict);
                    }
                }
                None => return Ok(dict),
            }
            continue;
        };
        let Some(index) = top.entries.iter().position(|(k, _)| py_eq(k, &key)) else {
            top.entries.push((key, value));
            continue;
        };
        let old = std::mem::replace(&mut top.entries[index].1, Value::None);
        match (old, value) {
            (Value::Dict(old), Value::Dict(new)) => stack.push(UpdateFrame {
                entries: old.into_pairs(),
                update: new.into_pairs().into_iter(),
                slot: index,
            }),
            (old @ Value::Model(_), new @ Value::Dict(_)) if mode == Update::Settings => {
                top.entries[index].1 = old;
                drop_value(new);
                for frame in stack {
                    drop_dict(dict_of(frame.entries));
                    frame.update.for_each(|(k, v)| {
                        drop_value(k);
                        drop_value(v);
                    });
                }
                return Err(DictOverModel);
            }
            (old, new) => {
                top.entries[index].1 = new;
                drop_value(old);
            }
        }
    }
}

/// Runs `f` on the dict that `keys` lead to below `root` the way
/// `node = node.setdefault(key, {})` does while `node` is a dict: a missing key gets an
/// empty dict, a dict is entered, and any other value ends the walk, `f` then getting
/// `None`. Entries keep their order.
pub(crate) fn at_path<R>(
    root: &mut Dict,
    keys: &[String],
    f: impl FnOnce(Option<&mut Dict>) -> R,
) -> R {
    // The entries of each dict on the way, and the index of the entry entered.
    let mut above: Vec<(Vec<(Value, Value)>, usize)> = Vec::new();
    let mut entries = std::mem::take(root).into_pairs();
    let mut reached = true;
    for key in keys {
        let index = match entries
            .iter()
            .position(|(k, _)| matches!(k, Value::Str(s) if s == key))
        {
            Some(index) => index,
            None => {
                entries.push((Value::Str(key.clone()), Value::Dict(Dict::new())));
                entries.len() - 1
            }
        };
        let child = match &mut entries[index].1 {
            Value::Dict(child) => std::mem::take(child).into_pairs(),
            _ => {
                reached = false;
                break;
            }
        };
        above.push((entries, index));
        entries = child;
    }
    let mut node = dict_of(entries);
    let result = f(reached.then_some(&mut node));
    while let Some((mut entries, index)) = above.pop() {
        entries[index].1 = Value::Dict(node);
        node = dict_of(entries);
    }
    *root = node;
    result
}

/// The levels of containers in `value`: lists, tuples, sets, dicts and models, a leaf 0.
#[must_use]
pub fn depth(value: &Value) -> usize {
    let mut deepest = 0;
    let mut pending = vec![(value, 0usize)];
    while let Some((item, above)) = pending.pop() {
        let level = above.saturating_add(1);
        match item {
            Value::List(items)
            | Value::Tuple(items)
            | Value::Set(items)
            | Value::FrozenSet(items) => {
                deepest = deepest.max(level);
                pending.extend(items.iter().map(|child| (child, level)));
            }
            Value::Dict(dict) => {
                deepest = deepest.max(level);
                for (key, child) in dict.iter() {
                    pending.push((key, level));
                    pending.push((child, level));
                }
            }
            Value::Model(instance) => {
                deepest = deepest.max(level);
                let extra = instance.extra.iter().flatten();
                let private = instance.private.iter().flatten();
                for (_, child) in instance.dict.iter().chain(extra).chain(private) {
                    pending.push((child, level));
                }
            }
            _ => {}
        }
    }
    deepest
}

/// Levels up to which a call into the recursive walks of `eos-pydantic` runs on the stack of
/// the caller.
const INLINE_DEPTH: usize = 64;

/// The stack a level of a value takes in the recursive walks of `eos-pydantic`, about ten
/// times what its validation of nested lists and dicts needs without optimization (16 MiB
/// for 10,000 levels).
const STACK_PER_LEVEL: usize = 16 << 10;

/// The stack besides the levels.
const STACK_BASE: usize = 8 << 20;

/// Runs `f`, a call into `eos-pydantic` with a value of `depth` levels, on a stack it
/// cannot run out of: the caller's for a flat value, else that of a thread with
/// [`STACK_PER_LEVEL`] bytes a level.
///
/// # Errors
///
/// `MemoryError` if the system gives no thread with that stack.
pub(crate) fn on_stack_for<R: Send>(
    depth: usize,
    f: impl FnOnce() -> R + Send,
) -> Result<R, crate::exceptions::Error> {
    if depth <= INLINE_DEPTH {
        return Ok(f());
    }
    let size = depth
        .saturating_mul(STACK_PER_LEVEL)
        .saturating_add(STACK_BASE);
    std::thread::scope(|scope| {
        match std::thread::Builder::new().stack_size(size).spawn_scoped(scope, f) {
            Ok(thread) => match thread.join() {
                Ok(result) => Ok(result),
                Err(panic) => std::panic::resume_unwind(panic),
            },
            Err(error) => Err(crate::exceptions::PyError::new(
                "MemoryError",
                format!("no thread with a stack of {size} bytes for a value {depth} levels deep: {error}"),
            )
            .into()),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `0` in `levels` nested dicts of the key `"a"`.
    fn nested(levels: usize) -> Value {
        (0..levels).fold(Value::from(0), |value, _| {
            Value::Dict(Dict::from_str_pairs(vec![("a".into(), value)]))
        })
    }

    /// An error of `leaf` after a deep value was rebuilt drops what is rebuilt level by
    /// level, on a thread of 2 MiB (a stack overflow ends the test binary).
    #[test]
    fn rebuild_drops_what_an_error_leaves() {
        let thread = std::thread::Builder::new().stack_size(2 << 20).spawn(|| {
            let dict = Dict::from_str_pairs(vec![
                ("deep".into(), nested(30000)),
                ("flat".into(), Value::from(1)),
            ]);
            let rebuilt = rebuild_dict(
                &dict,
                |_, level| level == 0,
                |value, _| match value {
                    Value::Int(_) => Err(()),
                    other => Ok(clone(other)),
                },
            );
            drop_dict(dict);
            rebuilt.is_err()
        });
        assert!(matches!(
            thread.map(std::thread::JoinHandle::join),
            Ok(Ok(true))
        ));
    }
}
