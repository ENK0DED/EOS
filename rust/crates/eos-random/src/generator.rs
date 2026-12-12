//! numpy's `Generator` and `default_rng`.
//!
//! Port of `numpy/random/_generator.pyx` (numpy 2.4.6): `default_rng` with an int seed and
//! the one method the reference calls, `standard_normal(size)` with an int size
//! (`akkudoktoreos/optimization/search/warmstart.py:141`).

use crate::distributions::random_standard_normal_fill;
use crate::pcg64::Pcg64;

/// A `numpy.random.Generator` on a [`Pcg64`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Generator {
    bit_generator: Pcg64,
}

/// Returns `np.random.default_rng(seed)` for a non-negative int seed: `Generator(PCG64(seed))`.
///
/// A seed of more than 128 bits is a `SeedSequence` of its words, see
/// [`crate::SeedSequence::new`] and [`Generator::new`].
#[must_use]
pub fn default_rng(seed: u128) -> Generator {
    Generator::new(Pcg64::from_int(seed))
}

impl Generator {
    /// Returns the generator on a bit generator: `Generator(bit_generator)`.
    #[must_use]
    pub fn new(bit_generator: Pcg64) -> Self {
        Self { bit_generator }
    }

    /// Returns the bit generator, `Generator.bit_generator`.
    #[must_use]
    pub fn bit_generator(&self) -> &Pcg64 {
        &self.bit_generator
    }

    /// Returns the bit generator for drawing raw outputs from it.
    pub fn bit_generator_mut(&mut self) -> &mut Pcg64 {
        &mut self.bit_generator
    }

    /// Returns `standard_normal(size)`: `size` draws of the standard normal distribution
    /// as a float64 array.
    ///
    /// The draws continue the stream: several calls give the draws of one call of the
    /// summed size. A size of 0 draws nothing.
    pub fn standard_normal(&mut self, size: usize) -> Vec<f64> {
        let mut out = vec![0.0; size];
        random_standard_normal_fill(&mut self.bit_generator, &mut out);
        out
    }
}
