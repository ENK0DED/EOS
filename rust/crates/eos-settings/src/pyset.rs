//! The order in which CPython 3.13 iterates a `set` of strings, with `PYTHONHASHSEED=0`.
//!
//! pydantic-settings picks the name an init value is passed under with
//! `next(iter(init_kwarg_names & matchable_names))` (`main.py:
//! _settings_restore_init_kwarg_names`): with two names of one field given, the first one in
//! the set's order wins. The order follows the hash of each string, SipHash-1-3 with the key
//! zero that `PYTHONHASHSEED=0` sets (`Python/pyhash.c`), over the PEP 393 bytes of the
//! string, and the probing of `Objects/setobject.c` (`set_add_entry`, `set_insert_clean`,
//! `set_table_resize`, `set_intersection`).

/// `hash(text)` with `PYTHONHASHSEED=0` (`unicode_hash`, `_Py_HashBytes`).
#[must_use]
pub fn str_hash(text: &str) -> i64 {
    let max = text.chars().map(u32::from).max().unwrap_or(0);
    let mut bytes = Vec::new();
    for c in text.chars() {
        let code = u32::from(c);
        if max < 0x100 {
            bytes.push(code.to_le_bytes()[0]);
        } else if max < 0x1_0000 {
            bytes.extend_from_slice(&code.to_le_bytes()[..2]);
        } else {
            bytes.extend_from_slice(&code.to_le_bytes());
        }
    }
    if bytes.is_empty() {
        return 0;
    }
    let hash = i64::from_ne_bytes(siphash13(0, 0, &bytes).to_ne_bytes());
    if hash == -1 { -2 } else { hash }
}

fn siphash13(k0: u64, k1: u64, src: &[u8]) -> u64 {
    let mut v0 = k0 ^ 0x736f_6d65_7073_6575;
    let mut v1 = k1 ^ 0x646f_7261_6e64_6f6d;
    let mut v2 = k0 ^ 0x6c79_6765_6e65_7261;
    let mut v3 = k1 ^ 0x7465_6462_7974_6573;
    let round = |v0: &mut u64, v1: &mut u64, v2: &mut u64, v3: &mut u64| {
        // HALF_ROUND(v0, v1, v2, v3, 13, 16)
        *v0 = v0.wrapping_add(*v1);
        *v2 = v2.wrapping_add(*v3);
        *v1 = v1.rotate_left(13) ^ *v0;
        *v3 = v3.rotate_left(16) ^ *v2;
        *v0 = v0.rotate_left(32);
        // HALF_ROUND(v2, v1, v0, v3, 17, 21)
        *v2 = v2.wrapping_add(*v1);
        *v0 = v0.wrapping_add(*v3);
        *v1 = v1.rotate_left(17) ^ *v2;
        *v3 = v3.rotate_left(21) ^ *v0;
        *v2 = v2.rotate_left(32);
    };
    let len = src.len();
    let (chunks, rest) = src.as_chunks::<8>();
    for chunk in chunks {
        let mi = u64::from_le_bytes(*chunk);
        v3 ^= mi;
        round(&mut v0, &mut v1, &mut v2, &mut v3);
        v0 ^= mi;
    }
    let mut tail = [0u8; 8];
    tail[..rest.len()].copy_from_slice(rest);
    let b = ((len as u64) << 56) | u64::from_le_bytes(tail);
    v3 ^= b;
    round(&mut v0, &mut v1, &mut v2, &mut v3);
    v0 ^= b;
    v2 ^= 0xff;
    round(&mut v0, &mut v1, &mut v2, &mut v3);
    round(&mut v0, &mut v1, &mut v2, &mut v3);
    round(&mut v0, &mut v1, &mut v2, &mut v3);
    (v0 ^ v1) ^ (v2 ^ v3)
}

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
