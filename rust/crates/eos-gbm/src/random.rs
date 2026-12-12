//! numpy's legacy random generator, as far as the regressor draws from it.
//!
//! Port of the parts of `numpy.random.RandomState` that
//! `sklearn/ensemble/_hist_gradient_boosting/gradient_boosting.py:BaseHistGradientBoosting.fit`
//! and `binning.py:_BinMapper.fit` use: seeding with an integer, `randint` below a bound
//! of at most 32 bits and `choice` with replacement. The generator is the Mersenne Twister
//! MT19937 (`numpy/random/src/mt19937/mt19937.c`).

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

    /// Returns a random integer in `0..=max`.
    ///
    /// Port of `numpy/random/src/distributions/distributions.c:
    /// buffered_bounded_masked_uint32`, the path of the legacy `randint` for a range of
    /// at most 32 bits: draws of 32 bits are masked to the bits of `max` and rejected
    /// while they exceed it. A range of one value draws nothing.
    pub fn bounded(&mut self, max: u32) -> u32 {
        if max == 0 {
            return 0;
        }
        let mut mask = max;
        mask |= mask >> 1;
        mask |= mask >> 2;
        mask |= mask >> 4;
        mask |= mask >> 8;
        mask |= mask >> 16;
        loop {
            let value = self.next_u32() & mask;
            if value <= max {
                return value;
            }
        }
    }

    /// Returns `self.choice(population, size, replace=True)`: `size` indices below
    /// `population`.
    ///
    /// Port of `numpy/random/mtrand.pyx:RandomState.choice` without probabilities, which is
    /// `randint(0, population, size)`.
    ///
    /// # Panics
    ///
    /// If `population` is 0 (numpy raises `ValueError`) or does not fit 32 bits.
    pub fn choice(&mut self, population: usize, size: usize) -> Vec<usize> {
        assert!(population > 0, "a must be greater than 0");
        let max = u32::try_from(population - 1).expect("population of at most 2^32");
        (0..size).map(|_| self.bounded(max) as usize).collect()
    }
}

/// Returns the seed the regressor derives from its `random_state` for the binning.
///
/// Port of `gradient_boosting.py:BaseHistGradientBoosting.fit`:
/// `check_random_state(random_state).randint(np.iinfo(np.uint32).max, dtype="u8")`, the
/// first draw of a new `RandomState(random_state)`.
#[must_use]
pub fn random_seed(random_state: u32) -> u32 {
    RandomState::new(random_state).bounded(u32::MAX - 1)
}
