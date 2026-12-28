//! The data layer of EOS (`core/dataabc.py`, `measurement/measurement.py`,
//! `measurement/batterycapacity.py`, `measurement/quality.py`) with plain Rust types.
//!
//! - [`record`]: `DataRecord` classes and records,
//! - [`sequence`]: `DataSequence`, records ordered by date-time, with resampled series,
//! - [`store`]: persistent and in-memory implementations of `RecordStore`,
//! - [`import`]: `DataImportMixin` (dict, JSON text, file, data frame),
//! - [`provider`] and [`container`]: `DataProvider` and `DataContainer`,
//! - [`foreign`]: what a log message says of an answer from outside,
//! - [`measurement`], [`batterycapacity`], [`quality`]: the measurement sequence.

pub mod batterycapacity;
pub mod container;
mod covered;
mod database;
pub mod difflib;
pub mod error;
pub mod foreign;
mod household;
pub mod import;
pub mod measurement;
pub mod presence;
pub mod provider;
pub mod pyjson;
pub mod quality;
pub mod record;
pub mod resample;
pub mod sequence;
pub mod series;
pub mod settings;
pub mod store;
pub mod timestamp;
pub mod validity;

pub use error::{DataError, Result};
