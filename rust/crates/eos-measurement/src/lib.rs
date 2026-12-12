//! The measurement package of EOS (`src/akkudoktoreos/measurement`), ported to Rust.
//!
//! - [`energy`]: `measurement/energy.py`, the quality-aware conversion of raw samples
//!   into energy intervals and of hourly energies into meter readings.
//!
//! `measurement/quality.py` (`SampleQuality`, `MeasurementSample`) is ported in
//! `eos_thermal::quality` today and moves into this crate once `eos-thermal` is merged
//! (`rust/PORTING.md`, section of `eos-measurement`).
//!
//! The rules of the port and the golden cases that prove them are in `rust/PORTING.md`.

pub mod energy;
pub mod error;

pub use error::Error;
