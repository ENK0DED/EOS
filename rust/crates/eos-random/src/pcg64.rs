//! numpy's `PCG64` bit generator.
//!
//! Port of `numpy/random/_pcg64.pyx:PCG64` and of `numpy/random/src/pcg64/pcg64.h`,
//! `pcg64.c` (numpy 2.4.6): the 128-bit linear congruential generator with the XSL-RR
//! output function, seeded from a [`SeedSequence`]. `default_rng` uses this one, not
//! `PCG64DXSM`. Only the 64-bit outputs are ported; numpy's 32-bit draws keep half a word
//! in the state (`has_uint32`), which no ported method uses.

use crate::seedsequence::SeedSequence;

/// `PCG_DEFAULT_MULTIPLIER_128`.
const PCG_DEFAULT_MULTIPLIER_128: u128 =
    (2_549_297_995_355_413_924_u128 << 64) | 4_865_540_595_714_422_341_u128;

/// The state of a `PCG64`: the 128-bit state and the odd increment of the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pcg64 {
    state: u128,
    inc: u128,
}

impl Pcg64 {
    /// Returns the generator seeded from a seed sequence: `PCG64(seed_sequence)`.
    ///
    /// Port of `PCG64.__init__`: `generate_state(4, np.uint64)` gives the words
    /// `[state high, state low, sequence high, sequence low]` for `pcg64_set_seed`.
    #[must_use]
    pub fn new(seed_sequence: &SeedSequence) -> Self {
        let words = seed_sequence.generate_state_u64(4);
        let initstate = (u128::from(words[0]) << 64) | u128::from(words[1]);
        let initseq = (u128::from(words[2]) << 64) | u128::from(words[3]);
        Self::srandom(initstate, initseq)
    }

    /// Returns the generator of an int seed: `PCG64(seed)`.
    #[must_use]
    pub fn from_int(seed: u128) -> Self {
        Self::new(&SeedSequence::from_int(seed))
    }

    /// Returns the generator with the given state and increment: a `PCG64` after
    /// `bit_generator.state = {"state": {"state": state, "inc": inc}, ...}`.
    ///
    /// The increment of a seeded generator is odd; numpy takes any value here and so does
    /// this. No half word is kept (`has_uint32` is 0).
    #[must_use]
    pub fn from_state(state: u128, inc: u128) -> Self {
        Self { state, inc }
    }

    /// `pcg_setseq_128_srandom_r`.
    fn srandom(initstate: u128, initseq: u128) -> Self {
        let mut rng = Self {
            state: 0,
            inc: (initseq << 1) | 1,
        };
        rng.step();
        rng.state = rng.state.wrapping_add(initstate);
        rng.step();
        rng
    }

    /// `pcg_setseq_128_step_r`.
    fn step(&mut self) {
        self.state = self
            .state
            .wrapping_mul(PCG_DEFAULT_MULTIPLIER_128)
            .wrapping_add(self.inc);
    }

    /// Returns the 128-bit state, `bit_generator.state["state"]["state"]`.
    #[must_use]
    pub fn state(&self) -> u128 {
        self.state
    }

    /// Returns the increment, `bit_generator.state["state"]["inc"]`.
    #[must_use]
    pub fn inc(&self) -> u128 {
        self.inc
    }

    /// Returns the next 64-bit output (`pcg64_next64`, numpy's `next_uint64`).
    ///
    /// Steps the state, then applies XSL-RR to the new state: the two halves xored and
    /// rotated right by the top 6 bits.
    pub fn next_u64(&mut self) -> u64 {
        self.step();
        let high = (self.state >> 64) as u64;
        let low = self.state as u64;
        (high ^ low).rotate_right((self.state >> 122) as u32)
    }

    /// Returns the next double in `[0, 1)` (`pcg64_double`, numpy's `next_double`).
    ///
    /// The top 53 bits of one output times `2**-53`.
    pub fn next_double(&mut self) -> f64 {
        (self.next_u64() >> 11) as f64 * (1.0 / 9_007_199_254_740_992.0)
    }

    /// Returns `bit_generator.random_raw(size)`: the next `size` 64-bit outputs.
    pub fn random_raw(&mut self, size: usize) -> Vec<u64> {
        (0..size).map(|_| self.next_u64()).collect()
    }
}
