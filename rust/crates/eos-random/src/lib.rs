//! numpy's random number generator, bit for bit.
//!
//! The reference draws random numbers in one place: `vehicle_rule_plan`
//! (`akkudoktoreos/optimization/search/warmstart.py:126`) calls
//! `np.random.default_rng(seed)` with a Python int seed and `standard_normal(n)` on the
//! generator. This crate ports exactly that from numpy 2.4.6: the seeding
//! ([`seedsequence`]), the bit generator ([`pcg64`]), numpy's ziggurat for the normal
//! distribution ([`distributions`], [`ziggurat`]) and the [`generator`] that combines them.
//! Other generator methods are not ported; another crate's normal distribution gives
//! other numbers.
//!
//! [`generator::Generator::standard_normal`] calls `log1p` and `exp` of the C library for
//! a small share of the draws, like numpy, so its bits depend on the C library: glibc 2.43
//! on x86-64 here (see `rust/PORTING.md`, "Random numbers"). The seeding and the raw stream
//! are integer arithmetic and the same on every platform.

pub mod distributions;
pub mod generator;
pub mod pcg64;
pub mod seedsequence;
pub mod ziggurat;

pub use generator::{Generator, default_rng};
pub use pcg64::Pcg64;
pub use seedsequence::SeedSequence;
