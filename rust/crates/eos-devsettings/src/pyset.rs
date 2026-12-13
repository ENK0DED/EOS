//! The order in which CPython 3.13 iterates a `set` of strings, with `PYTHONHASHSEED=0`.
//!
//! pydantic-settings picks the name an init value is passed under with
//! `next(iter(init_kwarg_names & matchable_names))` (`main.py:
//! _settings_restore_init_kwarg_names`): with two names of one field given, the first one in
//! the set's order wins. The order follows the hash of each string, SipHash-1-3 with the key
//! zero that `PYTHONHASHSEED=0` sets (`Python/pyhash.c`), over the PEP 393 bytes of the
//! string, and the probing of `Objects/setobject.c` (`set_add_entry`, `set_insert_clean`,
//! `set_table_resize`, `set_intersection`); the hash is `eos_pydantic::value::str_hash`.

use eos_pydantic::value::str_hash;

const MINSIZE: usize = 8;
const LINEAR_PROBES: usize = 9;
const PERTURB_SHIFT: u32 = 5;

/// A `set` of strings with CPython's table, without deletions.
#[derive(Debug, Clone)]
pub struct StrSet {
    table: Vec<Option<(String, i64)>>,
    fill: usize,
}

impl Default for StrSet {
    fn default() -> Self {
        Self::new()
    }
}

impl StrSet {
    /// `set()`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            table: vec![None; MINSIZE],
            fill: 0,
        }
    }

    /// `set(items)` of an iterable that is not a dict or a set: the items added one by one.
    pub fn from_items<'a>(items: impl IntoIterator<Item = &'a str>) -> Self {
        let mut set = Self::new();
        for item in items {
            set.add(item);
        }
        set
    }

    fn mask(&self) -> usize {
        self.table.len() - 1
    }

    /// Returns `len(set)`.
    #[must_use]
    pub fn len(&self) -> usize {
        self.fill
    }

    /// Returns whether the set is empty.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.fill == 0
    }

    /// Returns `key in set`.
    #[must_use]
    pub fn contains(&self, key: &str) -> bool {
        self.table.iter().flatten().any(|(k, _)| k == key)
    }

    /// `set.add(key)` (`set_add_entry`).
    pub fn add(&mut self, key: &str) {
        let hash = str_hash(key);
        let mask = self.mask();
        let mut i = usize::from_ne_bytes(hash.to_ne_bytes()) & mask;
        let mut perturb = u64::from_ne_bytes(hash.to_ne_bytes());
        loop {
            let probes = if i + LINEAR_PROBES <= mask {
                LINEAR_PROBES
            } else {
                0
            };
            for j in i..=i + probes {
                match &self.table[j] {
                    None => {
                        self.table[j] = Some((key.to_owned(), hash));
                        self.fill += 1;
                        if self.fill * 5 >= mask * 3 {
                            self.resize(if self.fill > 50000 {
                                self.fill * 2
                            } else {
                                self.fill * 4
                            });
                        }
                        return;
                    }
                    Some((existing, h)) if *h == hash && existing == key => return,
                    Some(_) => {}
                }
            }
            perturb >>= PERTURB_SHIFT;
            i = (i
                .wrapping_mul(5)
                .wrapping_add(1)
                .wrapping_add(perturb as usize))
                & mask;
        }
    }

    /// `set_table_resize(so, minused)`.
    fn resize(&mut self, minused: usize) {
        let mut size = MINSIZE;
        while size <= minused {
            size <<= 1;
        }
        let old = std::mem::replace(&mut self.table, vec![None; size]);
        for (key, hash) in old.into_iter().flatten() {
            self.insert_clean(key, hash);
        }
    }

    /// `set_insert_clean`.
    fn insert_clean(&mut self, key: String, hash: i64) {
        let mask = self.mask();
        let mut i = usize::from_ne_bytes(hash.to_ne_bytes()) & mask;
        let mut perturb = u64::from_ne_bytes(hash.to_ne_bytes());
        loop {
            if self.table[i].is_none() {
                self.table[i] = Some((key, hash));
                return;
            }
            if i + LINEAR_PROBES <= mask {
                for j in i + 1..=i + LINEAR_PROBES {
                    if self.table[j].is_none() {
                        self.table[j] = Some((key, hash));
                        return;
                    }
                }
            }
            perturb >>= PERTURB_SHIFT;
            i = (i
                .wrapping_mul(5)
                .wrapping_add(1)
                .wrapping_add(perturb as usize))
                & mask;
        }
    }

    /// Returns the items in the order Python iterates them.
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.table.iter().flatten().map(|(k, _)| k.as_str())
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
