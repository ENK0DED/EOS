//! numpy's legacy random generator, as far as the regressor draws from it.
//!
//! Port of the parts of `numpy.random.RandomState` that
//! `sklearn/ensemble/_hist_gradient_boosting/gradient_boosting.py:BaseHistGradientBoosting.fit`
//! and `binning.py:_BinMapper.fit` use: seeding with an integer, `randint` and `choice`
//! with replacement. The generator is the Mersenne Twister MT19937
//! (`numpy/random/src/mt19937/mt19937.c`).

use crate::ValueError;

/// Number of words of the generator state.
const STATE_WORDS: usize = 624;
/// Distance of the word that is mixed into each new word.
const SHIFT_WORDS: usize = 397;

/// `numpy.random.RandomState(seed)` with an integer seed.
#[derive(Debug, Clone)]
pub struct RandomState {
    /// The state words.
    key: [u32; STATE_WORDS],
    /// The next word to use; `STATE_WORDS` when new words must be generated first.
    position: usize,
}

impl RandomState {
    /// Returns `numpy.random.RandomState(seed)`.
    ///
    /// Port of `mt19937.c:mt19937_seed`: an integer seed fills the state with Knuth's
    /// linear generator. (An array seed is hashed in another way and not ported.)
    #[must_use]
    pub fn new(seed: u32) -> Self {
        let mut key = [0_u32; STATE_WORDS];
        let mut word = seed;
        for (position, slot) in (0_u32..).zip(key.iter_mut()) {
            *slot = word;
            word = 1_812_433_253_u32
                .wrapping_mul(word ^ (word >> 30))
                .wrapping_add(position + 1);
        }
        Self {
            key,
            position: STATE_WORDS,
        }
    }

    /// Replaces all state words by the next ones. Port of `mt19937.c:mt19937_gen`.
    fn generate(&mut self) {
        for position in 0..STATE_WORDS {
            let next = self.key[(position + 1) % STATE_WORDS];
            let mixed = (self.key[position] & 0x8000_0000) | (next & 0x7fff_ffff);
            let twist = if mixed & 1 == 1 { 0x9908_b0df } else { 0 };
            self.key[position] =
                self.key[(position + SHIFT_WORDS) % STATE_WORDS] ^ (mixed >> 1) ^ twist;
        }
        self.position = 0;
    }

    /// Returns the next 32 random bits. Port of `mt19937.h:mt19937_next`.
    pub fn next_u32(&mut self) -> u32 {
        if self.position == STATE_WORDS {
            self.generate();
        }
        let mut word = self.key[self.position];
        self.position += 1;
        word ^= word >> 11;
        word ^= (word << 7) & 0x9d2c_5680;
        word ^= (word << 15) & 0xefc6_0000;
        word ^= word >> 18;
        word
    }

    /// Returns the next 64 random bits: two draws of 32 bits, the first one high.
    /// Port of `mt19937.h:mt19937_next64`.
    pub fn next_u64(&mut self) -> u64 {
        let high = u64::from(self.next_u32());
        (high << 32) | u64::from(self.next_u32())
    }

    /// Returns a random integer in `0..=max`.
    ///
    /// Port of `numpy/random/src/distributions/distributions.c:
    /// random_bounded_uint64_fill` for one value with the masked method of the legacy
    /// `randint` (`buffered_bounded_masked_uint32`, `bounded_masked_uint64`): a range of
    /// one value draws nothing; a `max` of at most 32 bits takes draws of 32 bits (all of
    /// them for `u32::MAX`), a larger one draws of 64 bits; the draws are masked to the
    /// bits of `max` and rejected while they exceed it.
    pub fn bounded(&mut self, max: u64) -> u64 {
        if max == 0 {
            return 0;
        }
        // `gen_mask`: the smallest bit mask that covers `max`.
        let mut mask = max;
        mask |= mask >> 1;
        mask |= mask >> 2;
        mask |= mask >> 4;
        mask |= mask >> 8;
        mask |= mask >> 16;
        mask |= mask >> 32;
        if max <= u64::from(u32::MAX) {
            if max == u64::from(u32::MAX) {
                return u64::from(self.next_u32());
            }
            loop {
                let value = u64::from(self.next_u32()) & mask;
                if value <= max {
                    return value;
                }
            }
        }
        if max == u64::MAX {
            return self.next_u64();
        }
        loop {
            let value = self.next_u64() & mask;
            if value <= max {
                return value;
            }
        }
    }

    /// Returns `self.choice(population, size, replace=True)`: `size` indices below
    /// `population`.
    ///
    /// Port of `numpy/random/mtrand.pyx:RandomState.choice` without probabilities, which is
    /// `randint(0, population, size)` of `int64` (`_bounded_integers.pyx.in:_rand_int64`):
    /// no draws for a size of 0 or a population of one.
    ///
    /// # Errors
    ///
    /// In numpy's order: [`ValueError::EmptyPopulation`] for draws from a population of 0,
    /// [`ValueError::HighOutOfBounds`] for a population above `2^63`,
    /// [`ValueError::DimensionExceeded`] for `2^63` draws or more and
    /// [`ValueError::ArrayTooBig`] for `2^60` draws or more.
    ///
    /// # Panics
    ///
    /// Not for a size: below `2^60` draws numpy raises `MemoryError` where the machine
    /// cannot hold the rows, and this function ends the process there, like every
    /// allocation of Rust that fails. The reference draws 200 000 rows.
    pub fn choice(&mut self, population: usize, size: usize) -> Result<Vec<usize>, ValueError> {
        if population == 0 && size != 0 {
            return Err(ValueError::EmptyPopulation);
        }
        // `if np.prod(size) == 0: return np.empty(size, dtype=np.int64)`
        if size == 0 {
            return Ok(Vec::new());
        }
        // `high -= 1`, then `if high > ub: raise`
        let high = u64::try_from(population).expect("usize fits 64 bits") - 1;
        if high > i64::MAX.unsigned_abs() {
            return Err(ValueError::HighOutOfBounds);
        }
        // `np.empty(size, dtype=np.int64)`: the size and the bytes fit a signed 64 bit int.
        let size_bound = i64::MAX.unsigned_abs();
        let draws = u64::try_from(size).expect("usize fits 64 bits");
        if draws > size_bound {
            return Err(ValueError::DimensionExceeded);
        }
        if draws > size_bound / 8 {
            return Err(ValueError::ArrayTooBig);
        }
        Ok((0..size)
            .map(|_| usize::try_from(self.bounded(high)).expect("an index below the population"))
            .collect())
    }
}

/// Returns the seed the regressor derives from its `random_state` for the binning.
///
/// Port of `gradient_boosting.py:BaseHistGradientBoosting.fit`:
/// `check_random_state(random_state).randint(np.iinfo(np.uint32).max, dtype="u8")`, the
/// first draw of a new `RandomState(random_state)`.
#[must_use]
pub fn random_seed(random_state: u32) -> u32 {
    let seed = RandomState::new(random_state).bounded(u64::from(u32::MAX - 1));
    u32::try_from(seed).expect("a draw below 2^32 - 1")
}
