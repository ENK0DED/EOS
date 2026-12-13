//! The order in which CPython 3.13 iterates a `set` of strings, with `PYTHONHASHSEED=0`.
//!
//! pydantic-settings picks the name an init value is passed under with
//! `next(iter(init_kwarg_names & matchable_names))` (`main.py:
//! _settings_restore_init_kwarg_names`): with two names of one field given, the first one in
//! the set's order wins. The hash of a string and the order of a set built by adding items
//! one by one are those of eos-pydantic ([`str_hash`](eos_pydantic::value::str_hash),
//! [`py_set`]); this module adds the intersection (`set_intersection` of
//! `Objects/setobject.c`).

use eos_pydantic::value::{Value, py_set};

/// A `set` of strings, without deletions: the strings in the order they were added, and in
/// the order Python iterates them.
#[derive(Debug, Clone, Default)]
pub struct StrSet {
    added: Vec<String>,
    order: Vec<String>,
}

impl StrSet {
    /// `set()`.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// `set(items)` of an iterable that is not a dict or a set: the items added one by one.
    pub fn from_items<'a>(items: impl IntoIterator<Item = &'a str>) -> Self {
        let mut set = Self::new();
        for item in items {
            set.add(item);
        }
        set
    }

    /// Returns `len(set)`.
    #[must_use]
    pub fn len(&self) -> usize {
        self.added.len()
    }

    /// Returns whether the set is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.added.is_empty()
    }

    /// Returns `key in set`.
    #[must_use]
    pub fn contains(&self, key: &str) -> bool {
        self.added.iter().any(|k| k == key)
    }

    /// `set.add(key)`: a key the set holds changes nothing.
    pub fn add(&mut self, key: &str) {
        if self.contains(key) {
            return;
        }
        self.added.push(key.to_owned());
        let items = self.added.iter().map(|k| Value::Str(k.clone())).collect();
        self.order = py_set(items)
            .into_iter()
            .filter_map(|item| match item {
                Value::Str(text) => Some(text),
                _ => None,
            })
            .collect();
    }

    /// Returns the items in the order Python iterates them.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.order.iter().map(String::as_str)
    }

    /// `self & other` (`set_intersection`): the smaller set is walked, its items that the
    /// other holds are added in that order.
    #[must_use]
    pub fn intersection(&self, other: &Self) -> Self {
        let (big, small) = if other.len() > self.len() {
            (other, self)
        } else {
            (self, other)
        };
        let mut result = Self::new();
        for key in small.iter() {
            if big.contains(key) {
                result.add(key);
            }
        }
        result
    }
}
