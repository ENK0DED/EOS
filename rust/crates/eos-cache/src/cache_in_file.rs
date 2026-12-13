//! `cache_in_file` of `core/cache.py` and the state of its `key_context_hold`.

use std::collections::HashMap;
use std::sync::{Mutex, PoisonError};

use eos_time::datetime::DateTime;

use crate::coreabc::Registry;

/// The state of one argument key: the context hash in use, when it was switched to and
/// the last held context hash.
pub type KeyContextState = (String, Option<DateTime>, Option<String>);

/// `_key_context_states` behind `_key_context_lock`.
#[derive(Debug, Default)]
pub struct KeyContextStates(pub Mutex<HashMap<String, KeyContextState>>);

/// `_key_context_states.clear()` under `_key_context_lock` (`CacheFileStore.clear(clear_all=True)`).
pub fn clear_key_context_states(registry: &Registry) {
    registry
        .class_vars::<KeyContextStates>()
        .0
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clear();
}
