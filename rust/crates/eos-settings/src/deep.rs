//! Walks over values whose depth the input sets (a JSON document, a variable name with many
//! nested delimiters, a model given as init value): the drop, the deep update and the
//! descent along a path of keys, each with a stack of its own on the heap instead of
//! recursion, so that a deep value needs no more of the thread's stack than a flat one.
//! Lists, tuples, sets, dicts and model instances (their fields, extra and private values)
//! are dropped level by level.
//!
//! `Clone` and [`py_eq`](eos_pydantic::value::py_eq) of a [`Value`] do not recurse on the Rust stack (eos-pydantic), so
//! the copies and comparisons here are theirs. `Drop` of a `Value` recurses once per level,
//! and so do Python's `deep_update`, `_merge_settings` and `_keep_out_of_config_file`.
//! Python raises `RecursionError` past its recursion limit; these return the result at any
//! depth (see `rust/PORTING.md`).
//!
//! A value the crate hands out whose depth the input sets comes in a [`Deep`], which drops
//! it with [`drop_value`]; the recursive `Drop` of a `Value` ends the process with a stack
//! overflow at about 30,000 levels of dicts on a thread of 2 MiB.
//!
//! Stopgap, kept: validation and serialization in eos-pydantic still drop copies of the input
//! with that recursive `Drop` (`validate_model` replaces `state.data`, the validated fields
//! so far, by a new copy before each field and drops the old one), so [`on_stack_for`] runs
//! them on a thread with a stack sized for the depth of the value.

use eos_pydantic::value::{Dict, Value};

/// A value that [`Deep`] can hold: dropped level by level.
pub trait Dispose: Sized {
    /// Drops the value container by container ([`drop_value`]).
    fn dispose(self);
    /// The empty value that takes the place of one handed out.
    #[must_use]
    fn empty() -> Self;
}

impl Dispose for Value {
    fn dispose(self) {
        drop_value(self);
    }
    fn empty() -> Self {
        Value::None
    }
}

impl Dispose for Dict {
    fn dispose(self) {
        drop_dict(self);
    }
    fn empty() -> Self {
        Dict::new()
    }
}

/// A value whose depth the input sets, dropped with [`drop_value`] instead of the recursive
/// `Drop` of [`Value`]. It derefs to the value; [`Deep::into_inner`]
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

impl<T: Dispose + Clone> Clone for Deep<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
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
            _ => return None,
        })
    }

    /// Takes the rebuilt value of the child last handed out.
    fn accept(&mut self, value: Value) {
        match self {
            Frame::Items { built, .. } => built.push(value),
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
        }
    }

    /// Drops what the frame has rebuilt, level by level.
    fn abandon(self) {
        match self {
            Frame::Items { built, .. } => drop_value(Value::List(built)),
            Frame::Pairs { built, .. } => drop_dict(dict_of(built)),
        }
    }
}

/// Rebuilds `dict`: the containers below it that `enter` admits (given the value and its
/// level, the dict at 0) with their items rebuilt in order, every other value and every key
/// mapped by `leaf`. The first error of `leaf` in that order ends the walk, and what was
/// rebuilt so far is dropped level by level.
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

/// `dict[key] = value`: an equal key keeps its place and its key object; the value it
/// replaces and the key given are dropped level by level.
pub fn insert(dict: &mut Dict, key: Value, value: Value) {
    match dict.get_mut(&key) {
        Some(slot) => {
            drop_value(std::mem::replace(slot, value));
            drop_value(key);
        }
        None => dict.insert(key, value),
    }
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

/// A dict being updated: the dict, the rest of its update and its key in the parent.
struct UpdateFrame {
    dict: Dict,
    update: std::vec::IntoIter<(Value, Value)>,
    key: Option<Value>,
}

/// What [`update`] does with an entry of the update whose key the dict holds.
enum Step {
    /// Both are dicts: merge the update into the dict taken out under the key.
    Merge(Dict, Dict),
    /// The value was replaced.
    Replaced,
    /// A dict over a model with [`Update::Settings`].
    Stop,
}

/// `mapping` updated by `update` in the order of the update: a key `mapping` holds keeps
/// its place and its key object, a new key goes to the end, and where both values are
/// dicts they merge the same way. Keys are looked up as a dict does (`Dict::get_mut`).
///
/// # Errors
///
/// [`DictOverModel`] with [`Update::Settings`] for a dict in the update over a model, the
/// first in that order.
pub(crate) fn update(mapping: Dict, update: Dict, mode: Update) -> Result<Dict, DictOverModel> {
    let mut stack = vec![UpdateFrame {
        dict: mapping,
        update: update.into_pairs().into_iter(),
        key: None,
    }];
    loop {
        let Some(top) = stack.last_mut() else {
            return Ok(Dict::new());
        };
        let Some((key, value)) = top.update.next() else {
            let Some(done) = stack.pop() else {
                return Ok(Dict::new());
            };
            match (stack.last_mut(), done.key) {
                (Some(parent), Some(key)) => {
                    if let Some(slot) = parent.dict.get_mut(&key) {
                        *slot = Value::Dict(done.dict);
                    }
                }
                _ => return Ok(done.dict),
            }
            continue;
        };
        let step = match top.dict.get_mut(&key) {
            None => {
                top.dict.insert(key, value);
                continue;
            }
            Some(Value::Dict(old)) if matches!(value, Value::Dict(_)) => {
                let Value::Dict(new) = value else {
                    continue;
                };
                Step::Merge(std::mem::take(old), new)
            }
            Some(Value::Model(_))
                if mode == Update::Settings && matches!(value, Value::Dict(_)) =>
            {
                drop_value(value);
                Step::Stop
            }
            Some(slot) => {
                drop_value(std::mem::replace(slot, value));
                Step::Replaced
            }
        };
        match step {
            Step::Merge(old, new) => stack.push(UpdateFrame {
                dict: old,
                update: new.into_pairs().into_iter(),
                key: Some(key),
            }),
            Step::Replaced => drop_value(key),
            Step::Stop => {
                drop_value(key);
                for frame in stack {
                    drop_dict(frame.dict);
                    frame.update.for_each(|(k, v)| {
                        drop_value(k);
                        drop_value(v);
                    });
                }
                return Err(DictOverModel);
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
    // Each dict on the way, with the key of the dict taken out of it.
    let mut above: Vec<(Dict, Value)> = Vec::new();
    let mut node = std::mem::take(root);
    let mut reached = true;
    for key in keys {
        let key = Value::Str(key.clone());
        if node.get(&key).is_none() {
            node.insert(key.clone(), Value::Dict(Dict::new()));
        }
        let child = match node.get_mut(&key) {
            Some(Value::Dict(child)) => std::mem::take(child),
            _ => {
                reached = false;
                break;
            }
        };
        above.push((node, key));
        node = child;
    }
    let result = f(reached.then_some(&mut node));
    while let Some((mut parent, key)) = above.pop() {
        if let Some(slot) = parent.get_mut(&key) {
            *slot = Value::Dict(node);
        }
        node = parent;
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

/// Levels up to which a call into `eos-pydantic` runs on the stack of the caller.
const INLINE_DEPTH: usize = 64;

/// The stack a level of a value takes in validation and serialization of `eos-pydantic`
/// (16 MiB for 1,000 levels): the recursive drop of the copies they make, the serializer.
const STACK_PER_LEVEL: usize = 16 << 10;

/// The stack besides the levels.
const STACK_BASE: usize = 8 << 20;

/// Runs `f`, a call into `eos-pydantic` with a value of `depth` levels, on a stack it
/// cannot run out of: the caller's for a flat value, else that of a thread with
/// [`STACK_PER_LEVEL`] bytes a level.
///
/// Stopgap, kept: validation of `eos-pydantic` drops copies of its input recursively (see
/// the module documentation).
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
                    other => Ok(other.clone()),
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
