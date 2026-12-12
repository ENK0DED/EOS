//! Values the crate owns and lets go of, taken apart without recursion.
//!
//! `eos-pydantic` drops a [`Value`] by recursion, and so ends the process with a stack
//! overflow for a value nested more deeply than its thread's stack allows (on a 2 MiB
//! stack without optimization: about 2,600 nested lists, 1,900 dicts, 1,600 models). The
//! helpers of this crate refuse inputs deeper than [`crate::pydantic::DEPTH_LIMIT`]
//! before they copy them, but they also own values whose depth nothing bounds: what a
//! `default` of [`crate::pyjson::dumps`] returns, the value of a computed field, a private
//! attribute or a default given to [`crate::pydantic::PrivateStore`]. Each of those is
//! held as an [`Owned`], which [`dispose`]s it when the crate lets go of it: on success,
//! on an error, for a skipped entry, at a depth exit, for a default that was not used,
//! for a replaced snapshot.

use std::fmt;

use eos_pydantic::value::{ModelInstance, Value};

/// Drops `value` without recursion: every container is emptied onto a stack of its own
/// before it is freed, so that no drop of `eos-pydantic` meets a nested container.
pub fn dispose(value: Value) {
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Value::List(items)
            | Value::Tuple(items)
            | Value::Set(items)
            | Value::FrozenSet(items) => stack.extend(items),
            Value::Dict(dict) => {
                for (key, item) in dict.into_pairs() {
                    stack.push(key);
                    stack.push(item);
                }
            }
            Value::Model(model) => {
                let ModelInstance {
                    dict,
                    extra,
                    private,
                    ..
                } = *model;
                stack.extend(dict.into_iter().map(|(_, item)| item));
                stack.extend(extra.into_iter().flatten().map(|(_, item)| item));
                stack.extend(private.into_iter().flatten().map(|(_, item)| item));
            }
            _ => {}
        }
    }
}

/// A value the crate holds: [`dispose`]d when it is dropped.
pub(crate) struct Owned(Value);

impl Owned {
    pub(crate) fn new(value: Value) -> Self {
        Self(value)
    }

    pub(crate) fn get(&self) -> &Value {
        &self.0
    }

    /// The value, which the caller then owns.
    pub(crate) fn into_inner(mut self) -> Value {
        std::mem::replace(&mut self.0, Value::None)
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        dispose(std::mem::replace(&mut self.0, Value::None));
    }
}

/// The type of the value, not the value: `Debug` of `eos-pydantic` recurses.
impl fmt::Debug for Owned {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Owned(<{}>)", self.0.type_name())
    }
}

/// The items of a list or tuple the crate owns, handed out one after the other; those not
/// handed out are [`dispose`]d with it.
pub(crate) struct OwnedItems(std::vec::IntoIter<Value>);

impl OwnedItems {
    pub(crate) fn new(items: Vec<Value>) -> Self {
        Self(items.into_iter())
    }
}

impl Iterator for OwnedItems {
    type Item = Owned;

    fn next(&mut self) -> Option<Owned> {
        self.0.next().map(Owned::new)
    }
}

impl Drop for OwnedItems {
    fn drop(&mut self) {
        for item in self.0.by_ref() {
            dispose(item);
        }
    }
}
