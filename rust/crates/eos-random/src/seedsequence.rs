//! numpy's `SeedSequence`: turns a seed into the state of a bit generator.
//!
//! Port of `numpy/random/bit_generator.pyx` (numpy 2.4.6): `SeedSequence` with the default
//! pool size of 4 and no spawn key, `_int_to_uint32_array`, `hashmix` and `mix`. The seed is
//! hashed, not used as state: seeds 0 and 1 give unrelated streams. All arithmetic is on
//! 32-bit unsigned words and wraps, as in the Cython code.

/// `DEFAULT_POOL_SIZE`: number of 32-bit words of the entropy pool.
pub const DEFAULT_POOL_SIZE: usize = 4;

const INIT_A: u32 = 0x43b0_d7e5;
const MULT_A: u32 = 0x931e_8875;
const INIT_B: u32 = 0x8b51_f9dd;
const MULT_B: u32 = 0x58f3_8ded;
const MIX_MULT_L: u32 = 0xca01_f9dd;
const MIX_MULT_R: u32 = 0x4973_f715;
const XSHIFT: u32 = 16;

/// Returns the 32-bit words of a non-negative int, lowest first.
///
/// Port of `bit_generator.pyx:_int_to_uint32_array`, which `SeedSequence` applies to an int
/// seed: 0 is one word 0, other values have no leading zero words. A Python int can be
/// larger than `u128`; pass its words to [`SeedSequence::new`] directly. A negative seed
/// raises `ValueError("expected non-negative integer")` in Python; the planner's seeds come
/// from `range(...)` and are never negative.
#[must_use]
pub fn int_to_uint32_words(n: u128) -> Vec<u32> {
    let mut words = Vec::new();
    if n == 0 {
        words.push(0);
    }
    let mut rest = n;
    while rest > 0 {
        words.push((rest & 0xffff_ffff) as u32);
        rest >>= 32;
    }
    words
}

/// `hashmix(value, hash_const)`: hashes a word and advances the multiplier in `hash_const`.
fn hashmix(value: u32, hash_const: &mut u32) -> u32 {
    let mut value = value ^ *hash_const;
    *hash_const = hash_const.wrapping_mul(MULT_A);
    value = value.wrapping_mul(*hash_const);
    value ^ (value >> XSHIFT)
}

/// `mix(x, y)`: combines two words.
fn mix(x: u32, y: u32) -> u32 {
    let result = MIX_MULT_L
        .wrapping_mul(x)
        .wrapping_sub(MIX_MULT_R.wrapping_mul(y));
    result ^ (result >> XSHIFT)
}

/// A `SeedSequence` of numpy with the default pool size and no spawn key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeedSequence {
    pool: [u32; DEFAULT_POOL_SIZE],
}

impl SeedSequence {
    /// Returns the sequence of an entropy given as 32-bit words, lowest first.
    ///
    /// Port of `SeedSequence.__init__` and `mix_entropy`. The words are those
    /// `_coerce_to_uint32_array` makes of the seed: [`int_to_uint32_words`] for an int.
    #[must_use]
    pub fn new(entropy: &[u32]) -> Self {
        let mut mixer = [0_u32; DEFAULT_POOL_SIZE];
        let mut hash_const = INIT_A;
        // Add in the entropy up to the pool size.
        for (i, word) in mixer.iter_mut().enumerate() {
            *word = hashmix(entropy.get(i).copied().unwrap_or(0), &mut hash_const);
        }
        // Mix all bits together so late bits can affect earlier bits.
        for i_src in 0..DEFAULT_POOL_SIZE {
            for i_dst in 0..DEFAULT_POOL_SIZE {
                if i_src != i_dst {
                    mixer[i_dst] = mix(mixer[i_dst], hashmix(mixer[i_src], &mut hash_const));
                }
            }
        }
        // Add any remaining entropy, mixing each new entropy word with each pool word.
        for &word in entropy.iter().skip(DEFAULT_POOL_SIZE) {
            for pool_word in &mut mixer {
                *pool_word = mix(*pool_word, hashmix(word, &mut hash_const));
            }
        }
        Self { pool: mixer }
    }

    /// Returns the sequence of an int seed: `SeedSequence(seed)`.
    #[must_use]
    pub fn from_int(seed: u128) -> Self {
        Self::new(&int_to_uint32_words(seed))
    }

    /// Returns the entropy pool, `SeedSequence.pool`.
    #[must_use]
    pub fn pool(&self) -> [u32; DEFAULT_POOL_SIZE] {
        self.pool
    }

    /// Returns `generate_state(n_words, np.uint32)`.
    #[must_use]
    pub fn generate_state_u32(&self, n_words: usize) -> Vec<u32> {
        let mut hash_const = INIT_B;
        self.pool
            .iter()
            .cycle()
            .take(n_words)
            .map(|&word| {
                let mut data_val = word ^ hash_const;
                hash_const = hash_const.wrapping_mul(MULT_B);
                data_val = data_val.wrapping_mul(hash_const);
                data_val ^ (data_val >> XSHIFT)
            })
            .collect()
    }

    /// Returns `generate_state(n_words, np.uint64)`: twice as many 32-bit words, each pair
    /// read as one little-endian 64-bit word (the first of the pair is the low half).
    #[must_use]
    pub fn generate_state_u64(&self, n_words: usize) -> Vec<u64> {
        self.generate_state_u32(2 * n_words)
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[low, high]| u64::from(low) | (u64::from(high) << 32))
            .collect()
    }
}
