//! Walks over values whose depth the input sets (a JSON document, a variable name with many
//! nested delimiters): copy, comparison, drop, the deep update and the descent along a path
//! of keys, each with a stack of its own on the heap instead of recursion, so that a deep
//! value needs no more of the thread's stack than a flat one.
//!
//! `Clone`, `Drop` and [`py_eq`] of [`Value`] recurse once per level, and so do Python's
//! `deep_update`, `_merge_settings` and `_keep_out_of_config_file`. Python raises
//! `RecursionError` past its recursion limit; these return the result at any depth (see
//! `rust/PORTING.md`).

use eos_pydantic::value::{Dict, Value, py_eq};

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
    mut enter: impl FnMut(&Value, usize) -> bool,
    mut leaf: impl FnMut(&Value, usize) -> Result<Value, E>,
) -> Result<Value, E> {
    let mut stack = vec![root];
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

/// A copy of `value`: lists, tuples, sets and dicts copied level by level, any other value
/// by its `Clone`. Where Python shares a value between two places, the port holds a copy.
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

/// Drops `value` container by container.
pub fn drop_value(value: Value) {
    let mut pending = vec![value];
    while let Some(value) = pending.pop() {
        match value {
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
