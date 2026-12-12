//! `cachebox.TTLCache` of cachebox 6.2.11, the cache of the recent checks of the store.
//!
//! Ported from the sources of the tag `v6.2.11` (`src/policies/ttlpolicy.rs`,
//! `src/policies/wrapped.rs`, `src/pyclasses/ttlcache.rs`), for entries of size 1 (no
//! `getsizeof`):
//!
//! - The entries are a queue in the order of insertion; each ends its time to live at
//!   the time of its insertion plus `global_ttl`, and is expired from that time on
//!   (`expires_at <= now`).
//! - `get` returns the value of a live entry and changes nothing: an expired entry stays
//!   in the queue.
//! - An insert first drops the expired entries at the front of the queue, up to the
//!   first live one (`TTLPolicy::expire`); expired entries behind a live one stay.
//! - A key still in the queue, live or expired, keeps its place and gets the new value
//!   and a new time to live (`Occupied::replace`).
//! - A new key drops the front entry while the cache is full (`TTLPolicy::evict`, live or
//!   not) and goes last.
//!
//! The reference reads `SystemTime::now()` at each step; here the caller passes the time,
//! an [`Instant`] of a monotonic clock, once per call.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::Error;

/// A cache of at most `maxsize` entries, each live for `ttl` after its insertion.
#[derive(Debug, Clone)]
pub struct TtlCache<K, V> {
    maxsize: usize,
    ttl: Duration,
    /// `(key, end of the time to live, value)`, the oldest insertion first. `None` ends
    /// beyond the range of the clock: the entry never expires.
    entries: VecDeque<(K, Option<Instant>, V)>,
}

impl<K: PartialEq, V> TtlCache<K, V> {
    /// `TTLCache(maxsize, global_ttl)`: `maxsize` 0 is `isize::MAX` (`safe_non_zero!`).
    ///
    /// # Errors
    ///
    /// `ValueError` `global_ttl must be positive and non-zero` for a zero `ttl`.
    pub fn new(maxsize: usize, ttl: Duration) -> Result<Self, Error> {
        if ttl.is_zero() {
            return Err(Error::value("global_ttl must be positive and non-zero"));
        }
        Ok(Self::of_nonzero_ttl(maxsize, ttl))
    }

    /// [`Self::new`] of a `ttl` the caller knows is not zero (a zero one expires every
    /// entry at once).
    pub(crate) fn of_nonzero_ttl(maxsize: usize, ttl: Duration) -> Self {
        let maxsize = if maxsize == 0 {
            isize::MAX.unsigned_abs()
        } else {
            maxsize
        };
        Self {
            maxsize,
            ttl,
            entries: VecDeque::new(),
        }
    }

    /// `global_ttl`.
    #[must_use]
    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// `cache.get(key)` at `now`: the value of the entry of `key` if it is live.
    #[must_use]
    pub fn get(&self, key: &K, now: Instant) -> Option<&V> {
        self.entries
            .iter()
            .find(|(entry_key, _, _)| entry_key == key)
            .filter(|(_, expires, _)| !is_expired(*expires, now))
            .map(|(_, _, value)| value)
    }

    /// `cache[key] = value` at `now`.
    pub fn insert(&mut self, key: K, value: V, now: Instant) {
        // `ExpiringHandle::new` reads the time before the entry is looked up.
        let expires = now.checked_add(self.ttl);
        self.expire(now);
        if let Some(entry) = self
            .entries
            .iter_mut()
            .find(|(entry_key, _, _)| *entry_key == key)
        {
            entry.1 = expires;
            entry.2 = value;
            return;
        }
        while self.entries.len() >= self.maxsize {
            self.entries.pop_front();
        }
        self.entries.push_back((key, expires, value));
    }

    /// `len(cache)`: the entries in the queue, expired ones included.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// `not cache`.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// `cache.clear()`.
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// `TTLPolicy::expire`: drops the expired entries at the front.
    fn expire(&mut self, now: Instant) {
        while self
            .entries
            .front()
            .is_some_and(|(_, expires, _)| is_expired(*expires, now))
        {
            self.entries.pop_front();
        }
    }
}

/// `expires_at <= now`.
fn is_expired(expires: Option<Instant>, now: Instant) -> bool {
    expires.is_some_and(|expires| expires <= now)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache(maxsize: usize) -> (TtlCache<u32, u32>, Instant) {
        (
            TtlCache::new(maxsize, Duration::from_secs(1)).expect("a cache"),
            Instant::now(),
        )
    }

    fn ms(start: Instant, millis: u64) -> Instant {
        start + Duration::from_millis(millis)
    }

    #[test]
    fn an_entry_expires_at_the_end_of_its_time_to_live() {
        let (mut cache, start) = cache(4);
        cache.insert(1, 10, start);
        assert_eq!(cache.get(&1, ms(start, 999)), Some(&10));
        assert_eq!(cache.get(&1, ms(start, 1000)), None);
        // A get drops nothing.
        assert_eq!(cache.len(), 1);
    }

    #[test]
    fn a_second_insert_renews_the_entry_in_its_place() {
        let (mut cache, start) = cache(2);
        cache.insert(1, 10, start);
        cache.insert(2, 20, ms(start, 100));
        cache.insert(1, 11, ms(start, 500));
        assert_eq!(cache.get(&1, ms(start, 1200)), Some(&11));
        assert_eq!(cache.get(&2, ms(start, 1200)), None);
        // The renewed entry is still first: a new key drops it, not the expired second.
        cache.insert(3, 30, ms(start, 1200));
        assert_eq!(cache.get(&1, ms(start, 1200)), None);
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn an_insert_drops_only_the_expired_front() {
        let (mut cache, start) = cache(3);
        cache.insert(1, 10, start);
        cache.insert(2, 20, start);
        cache.insert(1, 11, ms(start, 500));
        // 2 has expired behind the live 1 and stays; 3 makes the cache full.
        cache.insert(3, 30, ms(start, 1100));
        assert_eq!(cache.len(), 3);
        // An expired entry still in the queue is renewed in its place.
        cache.insert(2, 21, ms(start, 1100));
        assert_eq!(cache.get(&2, ms(start, 1100)), Some(&21));
        assert_eq!(cache.len(), 3);
    }

    #[test]
    fn a_zero_time_to_live_is_refused() {
        let error = TtlCache::<u32, u32>::new(1, Duration::ZERO).expect_err("refused");
        assert_eq!(
            error.to_string(),
            "global_ttl must be positive and non-zero"
        );
    }
}
